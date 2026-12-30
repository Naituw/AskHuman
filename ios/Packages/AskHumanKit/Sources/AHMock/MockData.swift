import Foundation
import CoreGraphics
import CoreText
import ImageIO
import UniformTypeIdentifiers
import AHProtocol
import AHCore
import AHStore

/// Sample content for previews, screenshots, UI tests and the demo mode of the app.
public enum MockData {
    public static let homeMacId = "mockhomemacmacmacmacmacmac"
    public static let officeMacId = "mockofficemacmacmacmacmac"

    public static func ms(_ date: Date) -> Int64 { Int64(date.timeIntervalSince1970 * 1000) }

    // MARK: Macs

    /// `knowTodos: false` is a pair of Macs whose AskHuman predates the todo messages. `pickTodos` is a pair
    /// that also takes the todos picked while answering (`caps.answerTodos`); the others still need an update
    /// for that, as the Macs of the app's last release do. `annotations` is a pair that takes notes written on the
    /// message (`caps.annotations`), as only the newest Macs do.
    public static func macs(
        now: Date = Date(), link: MacLink = .online, knowTodos: Bool = true, pickTodos: Bool = false, awayMode: Bool = false,
        annotations: Bool = false, attachmentAnnotations: Bool = false, htmlAnnotations: Bool = false,
        sessionHistoryMacs: Set<String> = [], historyPictureMacs: Set<String> = [],
        assetPreviewMacs: Set<String> = [], notes: Bool = false, taskSkills: Bool = true,
        inlineAssets: Bool = false, messageRefs: Bool = false, agentRefs: Bool = false,
        sessionMarks: Bool = false, homeDirectMode: Bool = false
    ) -> [MacState] {
        [
            MacState(
                id: homeMacId, name: "Home MacBook Pro", macName: "Home MacBook Pro", alias: nil, macIcon: DeviceIcon.macbook.rawValue,
                link: homeDirectMode && link == .brokerDown ? .macOffline : link,
                caps: Caps(
                    newTask: true, interject: true, watch: true, todos: knowTodos, answerTodos: knowTodos && pickTodos,
                    away: awayMode, annotations: annotations, attachmentAnnotations: attachmentAnnotations,
                    htmlAnnotations: htmlAnnotations, sessionHistory: sessionHistoryMacs.contains(homeMacId),
                    historyPictures: historyPictureMacs.contains(homeMacId), assetPreview: assetPreviewMacs.contains(homeMacId),
                    notes: notes, batchNoteAck: true, taskSkills: taskSkills, inlineAssets: inlineAssets, messageRefs: messageRefs,
                    agentRefs: agentRefs, sessionMarks: sessionMarks
                ),
                slot: SlotInfo(active: false, autoActivation: true),
                pairedAt: now.addingTimeInterval(-86_400 * 12), lastSeenAt: now, pendingCount: 0, pushStatus: "ok",
                directConnected: link == .online, isDirectMode: homeDirectMode
            ),
            MacState(
                id: officeMacId, name: "Office iMac", macName: "dev's iMac", alias: "Office iMac", macIcon: DeviceIcon.imac.rawValue, link: link,
                caps: Caps(
                    newTask: true, interject: true, watch: true, todos: knowTodos, answerTodos: knowTodos && pickTodos,
                    away: awayMode, annotations: annotations, sessionHistory: sessionHistoryMacs.contains(officeMacId),
                    historyPictures: historyPictureMacs.contains(officeMacId), messageRefs: messageRefs,
                    agentRefs: agentRefs, sessionMarks: sessionMarks
                ),
                slot: SlotInfo(active: true, autoActivation: false),
                pairedAt: now.addingTimeInterval(-86_400 * 3), lastSeenAt: now.addingTimeInterval(link == .online ? 0 : -3_600),
                pendingCount: 0, pushStatus: "ok"
            ),
        ]
    }

    // MARK: requests

    private static let cursor = AgentRef(kind: "cursor", label: "Cursor")
    private static let claude = AgentRef(kind: "claude", label: "Claude Code")
    private static let codex = AgentRef(kind: "codex", label: "Codex")

    static func hash(_ id: String) -> String { "h-" + id }

    /// A multi-question request with a Markdown message, attached files and recommendations.
    public static func migrationAsk(now: Date = Date()) -> RequestView {
        let message = """
        ## 数据库迁移方案

        我检查了 `users` 表的现状，有两条路可以走：

        | 方案 | 停机 | 风险 |
        |:--|--:|:--|
        | 在线双写 | 0 分钟 | 回滚复杂 |
        | 停机迁移 | 约 8 分钟 | 低 |

        > 生产库约 **2.1 亿**行，上一次类似迁移用了 7 分 40 秒。

        ```sql
        ALTER TABLE users ADD COLUMN locale TEXT NOT NULL DEFAULT 'en';
        ```

        完整的评估见附件。
        """
        return RequestView(
            id: "req-migration", kind: "ask", createdAt: ms(now.addingTimeInterval(-95)), agent: cursor,
            project: ProjectRef(key: "proj-humaninloop", name: "HumanInLoop"), sessionTitle: "Plan the users table migration",
            source: "cursor", contentHash: hash("migration"),
            ask: AskView(
                isMarkdown: true,
                message: MessageView(text: message, files: [
                    AssetRef(assetId: "asset-plan", name: "migration-plan.md", size: 4_812, mime: "text/markdown", isImage: false),
                    AssetRef(assetId: "asset-chart", name: "latency.png", size: 183_422, mime: "image/png", isImage: true, thumb: chartThumb),
                    AssetRef(assetId: "asset-diff", name: "schema.diff", size: 2_204, mime: "text/x-diff", isImage: false),
                ]),
                questions: [
                    QuestionView(text: "选择哪种迁移方式？", options: [
                        OptionView(text: "在线双写", recommended: true),
                        OptionView(text: "停机迁移", recommended: false),
                        OptionView(text: "先在影子库演练", recommended: false),
                    ]),
                    QuestionView(text: "需要同时回填历史数据吗？可多选。", options: [
                        OptionView(text: "回填 `locale`", recommended: true),
                        OptionView(text: "回填 `timezone`", recommended: false),
                        OptionView(text: "不回填", recommended: false),
                    ]),
                    QuestionView(text: "还有什么需要我注意的？", options: []),
                ],
                selectOnly: false, single: false
            )
        )
    }

    // MARK: Markdown showcase

    /// The Markdown showcase's message: soft line breaks, inline styles, a picture, a table with long
    /// cells, a Mermaid diagram, code, a quote and nested lists.
    private static var showcaseMessage: String {
        #"""
        ## 迁移评估报告

        **背景**
        我检查了 `orders` 表的现状，并比较了两种迁移方案。
        这一行本来是同一段里的下一行，Mac 弹窗会换行显示。
        第三行也一样。

        行内样式：**粗体**、*斜体*、~~删除线~~、`inline_code()`，链接 https://example.com/docs ，以及 [带文字的链接](https://example.com/guide)。

        ![架构示意（内联图片）](data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAPAAAABICAIAAABHru/dAAABM0lEQVR42u3SMQ3AIBRAQZbaqArGTrVQTWwIQQSy2FhqooHk95Kn4OXSeVUpTMkCBQR9l7G43J4tzX5saf3hv30GGmigjQYaaKCBBhpon4EGGmiggQbaaKCBBhpooIH2GWiggTYaaKCNBhpooH0GGmifgQYaaKOBBtpooIEG2meggfYZaKCBNhpooI0GGmigfQYaaJ+BBhpoo4EG2miggQbaZ6CB9hlooIE2GmigjQYaaKB9Bhpon4EGGmijgQbaaKCBBtpnoIEGGmiggTYaaKCBBhpooH0GGmiggQYaaKOBBhpon4EG2meggQbaaKCBNhpooIH2GWigfQYaaKCNBhpoo4EGGmifgQbaZ6CBBtpooIE2GmiggfYZaKB9BhpooI0GGmijgQYaaJ+/Ay3FCGiF6gUrYUkUUaJdygAAAABJRU5ErkJggg==)

        ### 方案对比

        | 方案 | 停机 | 风险 | 说明 |
        |:--|--:|:--|:--|
        | 在线双写 | 0 分钟 | 回滚复杂 | 先双写新旧两张表，校验一致后再切读流量；期间需要额外的监控与对账任务，回滚时要处理已写入新表的增量数据 |
        | 停机迁移 | 约 8 分钟 | 低 | 维护窗口内一次完成，过程简单可控，但需要提前公告并暂停写入 |

        ### 流程

        ```mermaid
        flowchart TD
          A[收到变更请求] --> B{是否需要停机?}
          B -- 是 --> C[公告维护窗口]
          B -- 否 --> D[开启双写]
          C --> E[执行迁移]
          D --> E
          E --> F[校验数据一致]
          F --> G((完成))
        ```

        ### 命令

        ```bash
        ./scripts/migrate.sh --table orders --batch 5000 --dry-run
        ```

        > 生产库约 **2.1 亿**行，上一次类似迁移用了 7 分 40 秒。

        1. 先在影子库演练
        2. 观察复制延迟（超过 30 秒就暂停）
           - 指标：`replica_lag_seconds`
           - 告警：值班群
        3. 切换读流量
        """#
    }

    /// A request that shows the Markdown rendering: soft line breaks, inline styles, a picture, a table
    /// with long cells, a Mermaid diagram, code, a quote and nested lists.
    public static func markdownAsk(now: Date = Date()) -> RequestView {
        let message = showcaseMessage
        return RequestView(
            id: "req-markdown", kind: "ask", createdAt: ms(now.addingTimeInterval(-30)), agent: cursor,
            project: ProjectRef(key: "proj-humaninloop", name: "HumanInLoop"), sessionTitle: "Plan the orders table migration",
            source: "cursor", contentHash: hash("markdown"),
            ask: AskView(
                isMarkdown: true,
                message: MessageView(text: message, files: []),
                questions: [
                    QuestionView(text: "选择哪种迁移方式？可以参考上面的**对比表**和流程图。", options: [
                        OptionView(text: "在线双写", recommended: true),
                        OptionView(text: "停机迁移", recommended: false),
                    ]),
                    QuestionView(text: "回填历史数据时批大小怎么定？\n建议先用 `5000`，观察复制延迟后再调整；超过 **30 秒**就暂停。", options: [
                        OptionView(text: "5000", recommended: true),
                        OptionView(text: "20000", recommended: false),
                    ]),
                    QuestionView(text: "还有什么需要我注意的？", options: []),
                ],
                selectOnly: false, single: false
            )
        )
    }

    public static func markdownOnly(now: Date = Date()) -> [InboxItem] {
        items([(homeMacId, "Home MacBook Pro", markdownAsk(now: now), true, -30)], now: now)
    }

    /// The showcase's tall message over two short select-only questions. The questions fit on the screen
    /// while the message is still a one-line placeholder (a message drawn by a web page has no height
    /// until the page says so): they must not count as read just because they looked close.
    public static func tallMessageAsk(now: Date = Date()) -> RequestView {
        RequestView(
            id: "req-tall", kind: "ask", createdAt: ms(now.addingTimeInterval(-30)), agent: cursor,
            project: ProjectRef(key: "proj-humaninloop", name: "HumanInLoop"), sessionTitle: "Plan the orders table migration",
            source: "cursor", contentHash: hash("tall"),
            ask: AskView(
                isMarkdown: true,
                message: MessageView(text: showcaseMessage, files: []),
                questions: [
                    QuestionView(text: "Which way?", options: [
                        OptionView(text: "Online", recommended: true),
                        OptionView(text: "Offline", recommended: false),
                    ]),
                    QuestionView(text: "Batch size?", options: [
                        OptionView(text: "5000", recommended: true),
                        OptionView(text: "20000", recommended: false),
                    ]),
                ],
                selectOnly: true, single: true
            )
        )
    }

    public static func tallMessageOnly(now: Date = Date()) -> [InboxItem] {
        items([(homeMacId, "Home MacBook Pro", tallMessageAsk(now: now), true, -30)], now: now)
    }

    // MARK: Links

    /// A request with a link of every kind, each on a line of its own (a link that wraps is one box to the
    /// accessibility tree, and a tap on its middle may land on the wrong half), a question that begins with a link
    /// (questions are drawn by the native renderer, the message by the web page; the link is first so that a tap
    /// near the start of the text is on it), and a Markdown file whose link is drawn by the native renderer in a
    /// sheet of its own.
    public static func linksAsk(now: Date = Date()) -> RequestView {
        let message = #"""
        ## 链接

        - 网页：[官方文档](https://example.com/guide)
        - 其它 App：[在地图里搜索](maps://?q=AskHuman)
        - 没有 App 认领的协议：[未安装的 App](ahdemo-unclaimed://open/panel?id=42&name=中文)
        - 邮件：[写信](mailto:hi@example.com)
        - 不会成为链接的写法：[脚本](javascript:alert(1))

        裸写的 ahdemo-unclaimed://bare/text 不会自动变成链接。
        """#
        return RequestView(
            id: "req-links", kind: "ask", createdAt: ms(now.addingTimeInterval(-30)), agent: cursor,
            project: ProjectRef(key: "proj-humaninloop", name: "HumanInLoop"), sessionTitle: "Try the links of a message",
            source: "cursor", contentHash: hash("links"),
            ask: AskView(
                isMarkdown: true,
                message: MessageView(text: message, files: [
                    AssetRef(assetId: "asset-links-note", name: "links-note.md", size: 96, mime: "text/markdown", isImage: false),
                ]),
                questions: [
                    QuestionView(text: "[地图里的搜索](maps://?q=AskHuman)，要先看看吗？", options: [
                        OptionView(text: "好", recommended: true),
                        OptionView(text: "不用", recommended: false),
                    ]),
                ],
                selectOnly: false, single: false
            )
        )
    }

    public static func linksOnly(now: Date = Date()) -> [InboxItem] {
        items([(homeMacId, "Home MacBook Pro", linksAsk(now: now), true, -30)], now: now)
    }

    // MARK: Pictures of every shape

    /// The pictures of the gallery request: what a Mac sends of a wide, a tall, a square and a
    /// panoramic one. The thumbnail keeps the shape of the original (as the Mac's does).
    private static let galleryPictures: [(id: String, name: String, width: Int, height: Int, hue: CGFloat)] = [
        ("asset-pic-wide", "wide-1.png", 1600, 900, 0.58),
        ("asset-pic-tall", "tall-2.png", 900, 1600, 0.08),
        ("asset-pic-square", "square-3.png", 1000, 1000, 0.33),
        ("asset-pic-panorama", "panorama-4.png", 2400, 600, 0.80),
    ]

    /// A message with four pictures that are not alike and a note: their thumbnails must all be squares
    /// that stay in their cells, and the viewer pages from one picture to the next.
    public static func galleryAsk(now: Date = Date()) -> RequestView {
        var files: [AssetRef] = galleryPictures.enumerated().map { index, shape in
            let edge = 192.0 / Double(max(shape.width, shape.height))
            let thumb = picture(
                number: index + 1, width: Int(Double(shape.width) * edge), height: Int(Double(shape.height) * edge),
                hue: shape.hue, type: .jpeg
            )
            return AssetRef(
                assetId: shape.id, name: shape.name, size: UInt64(120_000 + index * 40_000), mime: "image/png", isImage: true,
                thumb: thumb.map(Bytes.b64u)
            )
        }
        files.append(AssetRef(assetId: "asset-plan", name: "migration-plan.md", size: 4_812, mime: "text/markdown", isImage: false))
        return RequestView(
            id: "req-gallery", kind: "ask", createdAt: ms(now.addingTimeInterval(-30)), agent: cursor,
            project: ProjectRef(key: "proj-humaninloop", name: "HumanInLoop"), sessionTitle: "Review the new screens",
            source: "cursor", contentHash: hash("gallery"),
            ask: AskView(
                isMarkdown: true,
                message: MessageView(text: "四张截图：宽的、高的、方的和全景的，再加一份说明。", files: files),
                questions: [
                    QuestionView(text: "Do these look right?", options: [
                        OptionView(text: "Yes", recommended: true),
                        OptionView(text: "No", recommended: false),
                    ]),
                ],
                selectOnly: true, single: true
            )
        )
    }

    public static func galleryOnly(now: Date = Date()) -> [InboxItem] {
        items([(homeMacId, "Home MacBook Pro", galleryAsk(now: now), true, -30)], now: now)
    }

    /// A select-only form of three questions that does not fit on one screen: "Send" waits for a
    /// choice in each of them, and the hint under the count leads to the first one still open.
    public static func strictAsk(now: Date = Date()) -> RequestView {
        RequestView(
            id: "req-strict", kind: "ask", createdAt: ms(now.addingTimeInterval(-60)), agent: claude,
            project: ProjectRef(key: "proj-relay", name: "relay"), sessionTitle: "Choose the release settings",
            source: "claude", contentHash: hash("strict"),
            ask: AskView(
                isMarkdown: true,
                message: MessageView(text: "发布前需要确认三项设置。", files: []),
                questions: [
                    QuestionView(text: "发布到哪个渠道？", options: [
                        OptionView(text: "Stable", recommended: true),
                        OptionView(text: "Beta", recommended: false),
                        OptionView(text: "Nightly", recommended: false),
                        OptionView(text: "仅内部测试", recommended: false),
                        OptionView(text: "暂不发布", recommended: false),
                    ]),
                    QuestionView(text: "是否同时发布更新日志？", options: [
                        OptionView(text: "发布，并通知订阅者", recommended: true),
                        OptionView(text: "只发布，不通知", recommended: false),
                        OptionView(text: "不发布", recommended: false),
                        OptionView(text: "稍后再说", recommended: false),
                        OptionView(text: "先给我看草稿", recommended: false),
                    ]),
                    QuestionView(text: "发布后要在哪里通知团队？", options: [
                        OptionView(text: "Slack #releases", recommended: true),
                        OptionView(text: "邮件列表", recommended: false),
                        OptionView(text: "两者都要", recommended: false),
                        OptionView(text: "不用通知", recommended: false),
                        OptionView(text: "我自己来", recommended: false),
                    ]),
                ],
                selectOnly: true, single: true
            )
        )
    }

    public static func strictOnly(now: Date = Date()) -> [InboxItem] {
        items([(homeMacId, "Home MacBook Pro", strictAsk(now: now), true, -60)], now: now)
    }

    // MARK: Options that wrap

    /// Two select-only questions whose options break lines on purpose: the first has five options of one line and two of two
    /// lines, the second three of three lines. The breaks are in the texts, so the number of lines does not depend on how
    /// wide the screen is. The first card is the taller one and the one that can give up less height: the shape in which a
    /// page that hands its content a height of its own took the lines out of the options of the first card and left them
    /// cut to one line (`AskHumanOptionLayoutUITests`).
    public static func optionWrapAsk(now: Date = Date()) -> RequestView {
        RequestView(
            id: "req-wrap", kind: "ask", createdAt: ms(now.addingTimeInterval(-60)), agent: claude,
            project: ProjectRef(key: "proj-relay", name: "relay"), sessionTitle: "Choose the scope",
            source: "claude", contentHash: hash("wrap"),
            ask: AskView(
                isMarkdown: true,
                message: MessageView(text: "确认这次的范围。", files: []),
                questions: [
                    QuestionView(text: "选哪个方向？", options: [
                        OptionView(text: "方案 A", recommended: true),
                        OptionView(text: "方案 B", recommended: false),
                        OptionView(text: "方案 C", recommended: false),
                        OptionView(text: "方案 D", recommended: false),
                        OptionView(text: "方案 E", recommended: false),
                        OptionView(text: "只做底座\n其余 5 家再评估", recommended: false),
                        OptionView(text: "先实测隔离目录\n再起草规格", recommended: false),
                    ]),
                    QuestionView(text: "本次支持范围想做到哪一层？", options: [
                        OptionView(text: "L1 底座\nL2 隔离目录投放\nL3 防冲突护栏", recommended: false),
                        OptionView(text: "只做 L1 底座\n优先打通一家\n其余等验证后再接入", recommended: false),
                        OptionView(text: "L1 + L2 + L3 全套\n含空闲消息与 /new\n需要适配每家的目录约定", recommended: false),
                    ]),
                ],
                selectOnly: true, single: true
            )
        )
    }

    public static func optionWrapOnly(now: Date = Date()) -> [InboxItem] {
        items([(homeMacId, "Home MacBook Pro", optionWrapAsk(now: now), true, -60)], now: now)
    }

    public static func selectOnlyAsk(now: Date = Date()) -> RequestView {
        RequestView(
            id: "req-select", kind: "ask", createdAt: ms(now.addingTimeInterval(-600)), agent: claude,
            project: ProjectRef(key: "proj-relay", name: "relay"), source: "claude", contentHash: hash("select"),
            ask: AskView(
                isMarkdown: true,
                message: MessageView(text: "测试在 `node 20` 上通过，在 `node 22` 上有 2 个失败。", files: []),
                questions: [
                    QuestionView(text: "要把 CI 矩阵固定在 Node 20 吗？", options: [
                        OptionView(text: "固定在 Node 20", recommended: true),
                        OptionView(text: "继续修复 Node 22", recommended: false),
                    ]),
                ],
                selectOnly: true, single: true
            )
        )
    }

    public static func whatsNextAsk(now: Date = Date()) -> RequestView {
        RequestView(
            id: "req-next", kind: "ask", createdAt: ms(now.addingTimeInterval(-3_000)), agent: codex,
            project: ProjectRef(key: "proj-humaninloop", name: "HumanInLoop"), sessionTitle: "收尾 iOS 通知与分组的细节",
            source: "codex", contentHash: hash("next"),
            ask: AskView(
                isMarkdown: true,
                message: MessageView(text: "已完成：配对流程的单元测试与端到端测试。", files: []),
                questions: [
                    QuestionView(text: "接下来做什么？", options: [
                        OptionView(text: "补全 Agents 列表的空态", recommended: false, todo: true),
                        OptionView(text: "实现通知扩展的解密", recommended: true, todo: true),
                        OptionView(text: "整理 Markdown 渲染的快照测试", recommended: false, todo: true),
                    ]),
                ],
                selectOnly: false, single: true, whatsNext: true
            )
        )
    }

    /// A Stop confirmation, which a Mac that lists the live todo queue sends as an ask (`todoQueue`, docs/specs/todo-list-actions.md
    /// D10): the project's todos stand where the first option is, then "continue" and "end".
    public static func stopAsk(now: Date = Date()) -> RequestView {
        RequestView(
            id: "req-stop-ask", kind: "ask", createdAt: ms(now.addingTimeInterval(-2_000)), agent: claude,
            project: ProjectRef(key: "proj-humaninloop", name: "HumanInLoop"), sessionTitle: "收尾待办列表的操作",
            source: "claude", contentHash: hash("stop-ask"),
            ask: AskView(
                isMarkdown: true,
                message: MessageView(text: "Claude Code 想结束这一轮工作。", files: []),
                questions: [
                    QuestionView(text: "接下来做什么？", options: [
                        OptionView(text: "补全 Agents 列表的空态", recommended: false, todo: true),
                        OptionView(text: "继续对话", recommended: false),
                        OptionView(text: "结束对话", recommended: false),
                    ]),
                ],
                selectOnly: false, single: true, todoQueue: true
            )
        )
    }

    /// An ask whose project has no todo at all.
    public static func freshProjectAsk(now: Date = Date()) -> RequestView {
        RequestView(
            id: "req-fresh", kind: "ask", createdAt: ms(now.addingTimeInterval(-1_000)), agent: claude,
            project: ProjectRef(key: "proj-fresh", name: "fresh"), sessionTitle: "Start the fresh project",
            source: "claude", contentHash: hash("fresh"),
            ask: AskView(
                isMarkdown: true,
                message: MessageView(text: "新项目的第一个问题。", files: []),
                questions: [
                    QuestionView(text: "要先做哪一步？", options: [
                        OptionView(text: "搭好骨架", recommended: true),
                        OptionView(text: "先写文档", recommended: false),
                    ]),
                ],
                selectOnly: false, single: true
            )
        )
    }

    /// The demo's requests and, for the `todoPick` scenario, the two that show the todo list in its other places: a Stop
    /// confirmation of the same project and an ask of a project with no todos.
    public static func todoPickInbox(now: Date = Date()) -> [InboxItem] {
        inbox(now: now) + items([
            (homeMacId, "Home MacBook Pro", stopAsk(now: now), false, -2_000),
            (homeMacId, "Home MacBook Pro", freshProjectAsk(now: now), false, -1_000),
        ], now: now)
    }

    public static func permissionConfirm(now: Date = Date()) -> RequestView {
        RequestView(
            id: "req-permission", kind: "confirm", createdAt: ms(now.addingTimeInterval(-40)), agent: claude,
            project: ProjectRef(key: "proj-humaninloop", name: "HumanInLoop"), sessionTitle: "Fix the flaky login test",
            source: "claude", contentHash: hash("permission"),
            confirm: ConfirmView(
                title: "允许运行这条命令吗？",
                context: [
                    ConfirmFieldView(id: "tool", label: "工具", value: "Bash", kind: "text"),
                    ConfirmFieldView(id: "cwd", label: "目录", value: "~/Developer/HumanInLoop", kind: "path"),
                    ConfirmFieldView(id: "at", label: "时间", value: "\(ms(now.addingTimeInterval(-40)))", kind: "timestamp"),
                ],
                detail: ConfirmDetailView(
                    summary: "将整理后的 iOS 分支强制推送到远端（已启用 lease 保护）",
                    bodyMd: "```bash\ngit push --force-with-lease origin feature/ios\n```\n\n将覆盖远端分支上的 3 个提交。"
                ),
                choices: [
                    ConfirmChoiceView(wireIndex: 0, label: "允许一次", description: "只允许这一次", role: "primary", recommended: true),
                    ConfirmChoiceView(wireIndex: 2, label: "拒绝", description: "告诉 Agent 不要执行", role: "danger", recommended: false),
                ],
                defaultIndex: nil,
                input: ConfirmInputView(
                    id: "reason", label: "拒绝理由（可选）", placeholder: "例如：先在本地跑一遍测试", maxChars: 500,
                    visibleWhenIndex: 2, required: false
                ),
                dismissIndex: 2, submitLabel: "提交",
                expiresAt: ms(now.addingTimeInterval(540))
            )
        )
    }

    public static func stopConfirm(now: Date = Date()) -> RequestView {
        RequestView(
            id: "req-stop", kind: "confirm", createdAt: ms(now.addingTimeInterval(-7_200)), agent: cursor,
            project: ProjectRef(key: "proj-relay", name: "relay"), source: "cursor", contentHash: hash("stop"),
            confirm: ConfirmView(
                title: "Agent 想结束本轮工作",
                context: [ConfirmFieldView(id: "turns", label: "轮次", value: "14", kind: "text")],
                detail: ConfirmDetailView(summary: "已完成限流与错误映射，测试全部通过。", bodyMd: "已完成限流与错误映射，测试全部通过。"),
                choices: [
                    ConfirmChoiceView(wireIndex: 0, label: "结束", description: "", role: "primary", recommended: true),
                    ConfirmChoiceView(wireIndex: 1, label: "继续工作", description: "让 Agent 再检查一遍", role: "default", recommended: false),
                ],
                defaultIndex: nil,
                input: ConfirmInputView(
                    id: "more", label: "补充说明", placeholder: "还需要做什么？", maxChars: 800, visibleWhenIndex: 1, required: true
                ),
                dismissIndex: 0, submitLabel: "提交",
                expiresAt: ms(now.addingTimeInterval(86_400))
            )
        )
    }

    public static func inbox(now: Date = Date()) -> [InboxItem] {
        items([
            (homeMacId, "Home MacBook Pro", permissionConfirm(now: now), true, -40),
            (homeMacId, "Home MacBook Pro", migrationAsk(now: now), true, -95),
            (officeMacId, "Office iMac", selectOnlyAsk(now: now), false, -600),
            (homeMacId, "Home MacBook Pro", whatsNextAsk(now: now), false, -3_000),
            (officeMacId, "Office iMac", stopConfirm(now: now), false, -7_200),
        ], now: now)
    }

    static func groupNote(number: Int, mode: NoteReplyMode, minutesAgo: Int, text: String, now: Date) -> InboxItem {
        let id = "req-note-group-\(number)"
        let offset = -TimeInterval(minutesAgo * 60)
        let view = RequestView(
            id: id, kind: "ask", createdAt: ms(now.addingTimeInterval(offset)), agent: codex,
            project: ProjectRef(key: "proj-humaninloop", name: "HumanInLoop"), sessionTitle: "Refactor pairing timeouts",
            agentKey: "codex:pairing-timeouts", source: "codex", contentHash: hash(id),
            ask: AskView(isMarkdown: true, message: MessageView(text: text, files: []),
                         questions: [QuestionView(text: "", options: [OptionView(text: "Received", recommended: false)])],
                         selectOnly: true, single: true, isNote: true, replyMode: mode.rawValue)
        )
        return items([(homeMacId, "Home MacBook Pro", view, true, offset)], now: now)[0]
    }

    #if DEBUG
    enum ReportScene: String { case group, single, mixed, history }

    static func awayReportInbox(_ scene: ReportScene, now: Date) -> [InboxItem] {
        let lines = [
            "The timeout branch throws before retrying the request.",
            "The retry change is covered by the pairing tests.",
            "The timeout review is complete. All pairing tests passed."
        ]
        var views = lines.enumerated().map { index, text in
            groupNote(number: index + 1, mode: .interject, minutesAgo: 5 - index, text: text, now: now).view!
        }
        views[2].ask!.awayReport = true
        if scene == .single { views = [views[2]] }
        if scene == .history { views.removeFirst() }
        if scene == .mixed || scene == .history {
            var question = sessionQuestion().view!
            question.createdAt = ms(now)
            question.ask!.message.text = "Should I apply the retry change?"
            views.append(question)
        }
        return items(views.map { original in
            var view = original
            view.agent = cursor
            view.agentKey = "cursor:pairing-review"
            view.source = "cursor"
            view.sessionTitle = "Review pairing timeouts"
            return (homeMacId, "Home MacBook Pro", view, true, TimeInterval(view.createdAt - ms(now)) / 1000)
        }, now: now)
    }
    /// Finish the notes in the report scene, leaving its question open so the same exchanges can be read from the Mac.
    static func reportHistory(_ notes: [InboxItem]) -> [HistoryEntry] {
        notes.reversed().map { item in
            HistoryEntry(id: item.id, macId: item.macId, macName: item.macName, request: item.view!, outcome: .answered,
                         answers: [AnswerItem(q: 0, sel: [0])], receivedAt: item.receivedAt, finishedAt: item.receivedAt)
        }
    }

    static func reportExchange(_ entry: HistoryEntry) -> SessionExchange {
        let ask = entry.request.ask!
        return SessionExchange(id: entry.request.id, at: ms(entry.finishedAt), channel: "ios", markdown: ask.isMarkdown,
                               message: ask.message.text, qs: [SessionQuestion(text: "", selected: ["Received"])],
                               isNote: true, awayReport: ask.awayReport)
    }
    #endif

    static func notesPageInbox(mixed: Bool, now: Date) -> [InboxItem] {
        var notes = [
            groupNote(number: 1, mode: .interject, minutesAgo: 6,
                      text: "On it. I will go through the timeout branch of `PairingClient` first.", now: now),
            groupNote(number: 2, mode: mixed ? .wake : .interject, minutesAgo: 3,
                      text: "Done going through it:\n\n- A timeout throws `TimeoutError` directly.\n- Automatic retry was dropped to avoid duplicate charges.", now: now),
            groupNote(number: 3, mode: mixed ? .off : .interject, minutesAgo: 1,
                      text: "Conclusion: this is intended, not a bug. Retrying `POST /pair` needs an idempotency key first. I will leave it as is.", now: now)
        ]
        if mixed {
            notes.append(groupNote(number: 4, mode: .interject, minutesAgo: 0, text: "The read retries are unchanged.", now: now))
        }
        return notes + items([(homeMacId, "Home MacBook Pro", migrationAsk(now: now), true, -95)], now: now)
    }

    static func noteInbox(_ modes: [NoteReplyMode], now: Date) -> [InboxItem] {
        items(modes.enumerated().map { index, mode in
            let id = "req-note-\(mode.rawValue)"
            let title: String
            switch mode {
            case .interject: title = "Pairing timeout findings"
            case .wake: title = "Release checklist"
            case .off: title = "Session report"
            }
            let offset = -TimeInterval(index * 10)
            let view = RequestView(
                id: id, kind: "ask", createdAt: ms(now.addingTimeInterval(offset)), agent: codex,
                project: ProjectRef(key: "proj-humaninloop", name: "HumanInLoop"), sessionTitle: title,
                source: "codex", contentHash: hash(id),
                ask: AskView(
                    isMarkdown: true, message: MessageView(text: "The pairing timeout is reported as a `TimeoutError`.\n\nRetries remain enabled for reads.", files: []),
                    questions: [QuestionView(text: "", options: [OptionView(text: "Received", recommended: false)])],
                    // A note is never marked `annotatable`: a client that does not know notes would write on its fallback form.
                    selectOnly: true, single: true, annotatable: false, isNote: true, replyMode: mode.rawValue
                )
            )
            return (homeMacId, "Home MacBook Pro", view, true, offset)
        }, now: now)
    }

    /// Two long questions, both unread: the migration plan and a copy of it for another table.
    public static func longPair(now: Date = Date()) -> [InboxItem] {
        var second = migrationAsk(now: now)
        second.id = "req-migration-2"
        second.sessionTitle = "Plan the orders table migration"
        second.contentHash = hash("migration-2")
        return items([
            (homeMacId, "Home MacBook Pro", migrationAsk(now: now), true, -95),
            (homeMacId, "Home MacBook Pro", second, true, -120),
        ], now: now)
    }

    static func items(_ entries: [(String, String, RequestView, Bool, TimeInterval)], now: Date) -> [InboxItem] {
        entries.map { macId, macName, view, unread, offset in
            InboxItem(
                macId: macId, macName: macName, requestId: view.id,
                summary: RequestSummary(
                    id: view.id, kind: view.kind, project: view.project, agent: view.agent, sessionTitle: view.sessionTitle,
                    createdAt: view.createdAt, preview: view.previewLine, contentHash: view.contentHash, size: 2_048
                ),
                view: view, receivedAt: now.addingTimeInterval(offset), unread: unread, state: .pending
            )
        }
    }

    // MARK: history

    public static func history(now: Date = Date()) -> [HistoryEntry] {
        let earlier = RequestView(
            id: "req-old-1", kind: "ask", createdAt: ms(now.addingTimeInterval(-90_000)), agent: claude,
            project: ProjectRef(key: "proj-relay", name: "relay"), sessionTitle: "Cache the APNs token",
            source: "claude", contentHash: hash("old1"),
            ask: AskView(
                isMarkdown: true,
                message: MessageView(text: "要不要把 APNs 令牌缓存 50 分钟？", files: []),
                questions: [QuestionView(text: "缓存策略", options: [
                    OptionView(text: "缓存 50 分钟", recommended: true), OptionView(text: "每次都签名", recommended: false),
                ])],
                selectOnly: false, single: true
            )
        )
        let elsewhere = RequestView(
            id: "req-old-2", kind: "confirm", createdAt: ms(now.addingTimeInterval(-170_000)), agent: cursor,
            project: ProjectRef(key: "proj-humaninloop", name: "HumanInLoop"), source: "cursor", contentHash: hash("old2"),
            confirm: permissionConfirm(now: now).confirm
        )
        return [
            HistoryEntry(
                id: CachedRequest.key(homeMacId, earlier.id), macId: homeMacId, macName: "Home MacBook Pro", request: earlier,
                outcome: .answered, answers: [AnswerItem(q: 0, sel: [0])],
                receivedAt: now.addingTimeInterval(-90_000), finishedAt: now.addingTimeInterval(-89_940)
            ),
            HistoryEntry(
                id: CachedRequest.key(officeMacId, elsewhere.id), macId: officeMacId, macName: "Office iMac", request: elsewhere,
                outcome: .answeredElsewhere, by: "桌面弹窗",
                receivedAt: now.addingTimeInterval(-170_000), finishedAt: now.addingTimeInterval(-169_900)
            ),
        ]
    }

    // MARK: files

    /// Bytes for a mock attachment: a chart for images, text for the rest.
    public static func contents(of asset: AssetRef) -> Data {
        if asset.assetId == "asset-inline-code" { return Data(inlineLinksSampleSource.utf8) }
        if let data = findContents(of: asset) { return data }
        if let data = previewPictureContents(of: asset.assetId) { return data }
        if let index = galleryPictures.firstIndex(where: { $0.id == asset.assetId }) {
            let shape = galleryPictures[index]
            return picture(number: index + 1, width: shape.width, height: shape.height, hue: shape.hue, type: .png) ?? Data()
        }
        if let shape = historyPictureShape(of: asset.assetId) {
            return picture(number: shape.number, width: shape.width, height: shape.height, hue: shape.hue, type: .png) ?? Data()
        }
        if asset.isImage { return chartPNG() ?? Data() }
        switch asset.name {
        case "schema.diff":
            return Data("""
            --- a/schema.sql
            +++ b/schema.sql
            @@ -12,6 +12,7 @@ CREATE TABLE users (
               id BIGINT PRIMARY KEY,
               email TEXT NOT NULL,
            -  name TEXT
            +  name TEXT NOT NULL DEFAULT '',
            +  locale TEXT NOT NULL DEFAULT 'en',
               created_at TIMESTAMPTZ NOT NULL
             );
            """.utf8)
        case "links-note.md":
            return Data("""
            # 附件

            [附件里的链接](https://example.com/attachment)
            """.utf8)
        case "pricing-demo.html":
            return Data(htmlAnnotationDemoDocument.utf8)
        case "tokens-demo.html":
            return Data(htmlTokenDocument.utf8)
        case "inline_links.rs":
            return Data(inlineLinksSampleSource.utf8)
        default:
            return Data("""
            # 迁移评估

            ## 结论

            推荐 **在线双写**：零停机，代价是回滚更复杂。

            - 双写窗口：2 天
            - 校验：每小时抽样 10 万行
            - 回滚：关闭双写开关即可

            | 阶段 | 耗时 |
            |:--|--:|
            | 准备 | 1 天 |
            | 双写 | 2 天 |
            | 切换 | 10 分钟 |
            """.utf8)
        }
    }

    static func chartPNG() -> Data? { chart(width: 640, height: 360, type: .png) }

    /// A small JPEG preview of the chart, as a Mac attaches to an image asset.
    static let chartThumb: String = chart(width: 192, height: 108, type: .jpeg).map(Bytes.b64u) ?? ""

    private static func chart(width: Int, height: Int, type: UTType) -> Data? {
        guard let context = CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else { return nil }
        let scale = CGFloat(width) / 640
        context.setFillColor(CGColor(red: 0.96, green: 0.97, blue: 1, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        let bars: [CGFloat] = [0.35, 0.5, 0.42, 0.7, 0.62, 0.88, 0.75]
        for (index, value) in bars.enumerated() {
            context.setFillColor(CGColor(red: 0.2, green: 0.45 + CGFloat(index) * 0.05, blue: 0.95, alpha: 1))
            context.fill(CGRect(x: (40 + CGFloat(index) * 85) * scale, y: 30 * scale, width: 60 * scale, height: value * 280 * scale))
        }
        guard let image = context.makeImage() else { return nil }
        return encoded(image, as: type)
    }

    /// A picture of one hue with a frame and its number in the middle: its shape shows how a
    /// thumbnail crops it, its number which picture a viewer page holds.
    static func picture(number: Int, width: Int, height: Int, hue: CGFloat, type: UTType) -> Data? {
        guard width > 0, height > 0, let context = CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else { return nil }
        let size = CGFloat(min(width, height))
        context.setFillColor(color(hue: hue, saturation: 0.18, brightness: 1))
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        // The frame: its edges are what the square crop of a wide or a tall picture cuts off.
        let ink = color(hue: hue, saturation: 0.7, brightness: 0.75)
        let inset = size * 0.04
        context.setStrokeColor(ink)
        context.setLineWidth(size * 0.025)
        context.stroke(CGRect(x: inset, y: inset, width: CGFloat(width) - 2 * inset, height: CGFloat(height) - 2 * inset))
        let font = CTFontCreateWithName("Helvetica-Bold" as CFString, size * 0.5, nil)
        let attributes: [NSAttributedString.Key: Any] = [
            NSAttributedString.Key(kCTFontAttributeName as String): font,
            NSAttributedString.Key(kCTForegroundColorFromContextAttributeName as String): true,
        ]
        let line = CTLineCreateWithAttributedString(NSAttributedString(string: String(number), attributes: attributes))
        let box = CTLineGetBoundsWithOptions(line, .useGlyphPathBounds)
        context.setFillColor(ink)
        context.textPosition = CGPoint(x: (CGFloat(width) - box.width) / 2 - box.minX, y: (CGFloat(height) - box.height) / 2 - box.minY)
        CTLineDraw(line, context)
        guard let image = context.makeImage() else { return nil }
        return encoded(image, as: type)
    }

    private static func color(hue: CGFloat, saturation: CGFloat, brightness: CGFloat) -> CGColor {
        let sector = (hue - hue.rounded(.down)) * 6
        let index = Int(sector)
        let fraction = sector - CGFloat(index)
        let low = brightness * (1 - saturation)
        let falling = brightness * (1 - saturation * fraction)
        let rising = brightness * (1 - saturation * (1 - fraction))
        let (red, green, blue): (CGFloat, CGFloat, CGFloat)
        switch index % 6 {
        case 0: (red, green, blue) = (brightness, rising, low)
        case 1: (red, green, blue) = (falling, brightness, low)
        case 2: (red, green, blue) = (low, brightness, rising)
        case 3: (red, green, blue) = (low, falling, brightness)
        case 4: (red, green, blue) = (rising, low, brightness)
        default: (red, green, blue) = (brightness, low, falling)
        }
        return CGColor(red: red, green: green, blue: blue, alpha: 1)
    }

    private static func encoded(_ image: CGImage, as type: UTType) -> Data? {
        let data = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(data, type.identifier as CFString, 1, nil) else { return nil }
        CGImageDestinationAddImage(destination, image, nil)
        guard CGImageDestinationFinalize(destination) else { return nil }
        return data as Data
    }
}

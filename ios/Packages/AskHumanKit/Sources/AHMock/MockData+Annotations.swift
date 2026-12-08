import Foundation
import AHProtocol
import AHCore
import AHStore

extension MockData {
    /// The message of the annotation scenario. Two of its paragraphs are a single word: the UI tests select a word
    /// by pressing on it, and a one-word paragraph is an element of its own that can be pressed on.
    static let annotationsMessage = """
    ## Which cache?

    I compared two candidates for the session cache.

    Redis

    Memcached

    Redis can keep its data on disk when asked to, Memcached cannot. Both are fine for entries that live for ten minutes, \
    so the choice comes down to what else the project will want from the cache later.

    - Redis also offers lists and sorted sets
    - Memcached is simpler to run
    """

    /// A message taller than the screen, with a one-word paragraph at each end: from the top, a note on the last one is
    /// out of sight, which is where the way back to a passage from the list of notes has something to do.
    static let annotationsTallMessage: String = {
        let filler = String(repeating: "More words about the cache, its keys and how long they live. ", count: 3)
        var parts = ["## A long report", "Alpha"]
        for index in 1...16 {
            parts.append("Section \(index) goes on for a while, so that the end of the report is well down the page. " + filler)
        }
        parts += ["Omega", "That is all."]
        return parts.joined(separator: "\n\n")
    }()

    /// A request whose message takes notes, as the newest Macs offer them (`annotatable`). The `markdown` and
    /// `annotatable` switches make the two requests that must not offer them: one the Mac sent as plain text (it is
    /// drawn natively, which takes no notes), and one from a Mac that has no notes.
    public static func annotationsAsk(
        id: String = "req-notes", markdown: Bool = true, annotatable: Bool = true, message: String? = nil,
        now: Date = Date()
    ) -> RequestView {
        RequestView(
            id: id, kind: "ask", createdAt: ms(now.addingTimeInterval(-30)), agent: AgentRef(kind: "cursor", label: "Cursor"),
            project: ProjectRef(key: "proj-humaninloop", name: "HumanInLoop"), sessionTitle: "Choose the session cache",
            source: "cursor", contentHash: "h-" + id,
            ask: AskView(
                isMarkdown: markdown,
                message: MessageView(text: message ?? annotationsMessage, files: []),
                questions: [
                    QuestionView(text: "Which one should I use?", options: [
                        OptionView(text: "The first", recommended: true),
                        OptionView(text: "The second", recommended: false),
                    ]),
                ],
                selectOnly: false, single: true, annotatable: annotatable
            )
        )
    }

    /// The `annotations` scenario's requests, the newest first: one that takes notes, one drawn as plain text, one
    /// from a Mac that has none, and one whose message is taller than the screen.
    public static func annotationsInbox(now: Date = Date()) -> [InboxItem] {
        items([
            (homeMacId, "Home MacBook Pro", annotationsAsk(now: now), true, -30),
            (homeMacId, "Home MacBook Pro", annotationsAsk(id: "req-notes-plain", markdown: false, now: now), true, -60),
            (homeMacId, "Home MacBook Pro", annotationsAsk(id: "req-notes-off", annotatable: false, now: now), true, -90),
            (homeMacId, "Home MacBook Pro", annotationsAsk(id: "req-notes-tall", message: annotationsTallMessage, now: now), true, -120),
        ], now: now)
    }

    static let htmlAnnotationDemoDocument = """
    <!doctype html>
    <html lang="zh-CN">
    <head>
      <meta charset="utf-8">
      <title>Pricing Prototype</title>
      <style>
        body { font-family: -apple-system, BlinkMacSystemFont, sans-serif; padding: 16px; margin: 0; }
        .tabs { display: flex; gap: 8px; margin-bottom: 16px; }
        .tab { padding: 8px 14px; border-radius: 10px; border: 1px solid var(--ah-border); background: var(--ah-surface); color: var(--ah-text); font-weight: 600; cursor: pointer; }
        .tab.active { background: var(--ah-accent); color: #fff; border-color: transparent; }
        .card { border: 1px solid var(--ah-border); border-radius: 14px; padding: 16px; background: var(--ah-surface); margin-bottom: 14px; }
        .card h3 { margin: 0 0 6px; font-size: 18px; }
        .price { font-size: 28px; font-weight: 700; margin: 8px 0; }
        .cta { display: inline-block; padding: 10px 18px; border-radius: 10px; background: var(--ah-accent); color: #fff; border: 0; font-weight: 600; font-size: 15px; }
        .locked { user-select: none; -webkit-user-select: none; }
        .foot { font-size: 13px; color: var(--ah-muted); line-height: 1.5; }
      </style>
    </head>
    <body>
      <div class="tabs" role="tablist">
        <button id="tab-monthly" class="tab active" type="button" onclick="setBilling('monthly')">按月计费</button>
        <button id="tab-yearly" class="tab" type="button" onclick="setBilling('yearly')">按年计费</button>
      </div>
      <section class="card" id="pro-card">
        <h3 id="plan-heading">Pro 专业版</h3>
        <div class="price" id="plan-price">$12 / 月</div>
        <p class="desc">支持无限量云端同步与团队共享。</p>
        <button id="pro-cta" class="cta" type="button">立即升级</button>
      </section>
      <section class="card locked" id="locked-card" onselectstart="return false">
        <h3>不可选卡片测试</h3>
        <p id="locked-copy">这段锁定文案在划字模式下应支持自由选中并附注。</p>
      </section>
      <p class="foot">所有价格以美元计费，支持按年计费立省 25%，并享有 14 天退款保障。</p>
      <script>
        function setBilling(mode) {
          document.getElementById('tab-monthly').classList.toggle('active', mode === 'monthly');
          document.getElementById('tab-yearly').classList.toggle('active', mode === 'yearly');
          document.getElementById('plan-price').textContent = mode === 'yearly' ? '$9 / 月' : '$12 / 月';
        }
      </script>
    </body>
    </html>
    """

    public static func htmlAnnotationsInbox(now: Date = Date()) -> [InboxItem] {
        let message = """
        ## HTML 原型评审

        请检查下方内联 HTML 预览与附件 `pricing-demo.html`：

        ```html preview
        <div style="border:1px solid var(--ah-border);border-radius:12px;padding:14px;background:var(--ah-surface);">
          <h3 style="margin:0 0 8px;">内联卡片预览</h3>
          <p id="inline-desc" style="margin:0 0 10px;">点击右上角展开后可直接标注此内联 HTML。</p>
          <button id="inline-btn" type="button" style="padding:8px 14px;border-radius:8px;border:0;background:var(--ah-accent);color:#fff;font-weight:600;">确认发布</button>
        </div>
        ```
        """
        let req = RequestView(
            id: "req-html", kind: "ask", createdAt: ms(now.addingTimeInterval(-20)),
            agent: AgentRef(kind: "cursor", label: "Cursor"),
            project: ProjectRef(key: "proj-humaninloop", name: "HumanInLoop"),
            sessionTitle: "HTML Annotations QA",
            source: "cursor", contentHash: "h-req-html",
            ask: AskView(
                isMarkdown: true,
                message: MessageView(
                    text: message,
                    files: [
                        AssetRef(assetId: "asset-html", name: "pricing-demo.html", size: 1_840, mime: "text/html", isImage: false),
                        AssetRef(assetId: "asset-chart", name: "latency.png", size: 183_422, mime: "image/png", isImage: true, thumb: chartThumb),
                    ]
                ),
                questions: [
                    QuestionView(text: "这个原型可以直接上线吗？", options: [
                        OptionView(text: "通过", recommended: true),
                        OptionView(text: "按标注修改", recommended: false),
                    ]),
                ],
                selectOnly: false, single: true, annotatable: true
            )
        )
        return items([(homeMacId, "Home MacBook Pro", req, true, -20)], now: now)
    }
}

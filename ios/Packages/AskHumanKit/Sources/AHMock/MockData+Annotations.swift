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

    // No fallback colours: the banner loses its fill if the reader drops the theme declarations.
    private static let bannerStyle = """
    .banner { position: relative; display: block; box-sizing: border-box; width: 100%; appearance: none; border: 0; font: inherit; text-align: left;
      background: var(--primary); color: var(--primary-foreground); padding: 14px 18px; border-radius: 10px; }
    .banner::after { content: ""; position: absolute; right: 24px; top: 50%; transform: translateY(-50%);
      width: 20px; height: 20px; background: var(--orange); }
    """

    static let htmlTokenDocument = """
    <!doctype html>
    <html><head><style>\(bannerStyle)</style></head><body>
    <button class="banner">File banner</button>
    <p>Default document text</p>
    </body></html>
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
        // What the bar over each preview has to cope with: three previews in a row, a preview taller than the screen, and
        // text around them.
        let steps = (1...14).map { n in
            "<div class=\"step\"><span class=\"dot\">\(n)</span><div><h4>第 \(n) 步</h4><p>这一步的说明占两行：页眉只在块顶，读到中段时随正文滚走。</p></div></div>"
        }.joined(separator: "\n")
        let runMessage = """
        ## 连续的预览

        验证结果的三张图：

        ```html preview
        <style>
          .kpis { display: flex; gap: 10px; }
          .kpi { flex: 1; padding: 10px 12px; border-radius: 12px; background: var(--card, #f5f5f7); }
          .kpi small { display: block; color: var(--muted-foreground, #6c6c70); }
          .kpi b { font-size: 1.6em; }
        </style>
        <div class="kpis">
          <div class="kpi"><small>通过率</small><b style="color: var(--green, #1a8f3c);">98.2%</b></div>
          <div class="kpi"><small>平均耗时</small><b>1.4s</b></div>
          <div class="kpi"><small>失败用例</small><b style="color: var(--red, #d1242f);">3</b></div>
        </div>
        ```

        ```html preview
        <h4 style="margin: 0 0 6px;">各模块覆盖率</h4>
        <p style="margin: 0;">桌面端 92%，iOS 81%，中继 67%，命令行 88%。</p>
        ```

        ```html preview
        <p style="margin: 0;"><b>收到</b> → <b>渲染</b> → <b>标注</b> → <b>回传</b></p>
        ```

        下面这个预览比一屏还高：

        ```html preview
        <style>
          .step { display: flex; gap: 10px; margin: 0 0 8px; padding: 10px 12px; border: 1px solid var(--border, #d8d8dc); border-radius: var(--radius-lg, 12px); background: var(--card, #f5f5f7); }
          .dot { flex: none; width: 24px; height: 24px; border-radius: 50%; background: var(--primary, #007aff); color: #fff; font: 600 13px/24px var(--font-sans, -apple-system, sans-serif); text-align: center; }
          h3, h4, p { margin: 0; }
          h4 { font-size: 1em; }
          p { color: var(--muted-foreground, #6c6c70); font-size: 0.9em; }
        </style>
        <h3 style="margin-bottom: 10px;">十四步流程</h3>
        \(steps)
        ```

        最后一行文字。
        """
        let runReq = RequestView(
            id: "req-html-run", kind: "ask", createdAt: ms(now.addingTimeInterval(-30)),
            agent: AgentRef(kind: "cursor", label: "Cursor"),
            project: ProjectRef(key: "proj-humaninloop", name: "HumanInLoop"),
            sessionTitle: "HTML Preview Bar QA",
            source: "cursor", contentHash: "h-req-html-run",
            ask: AskView(
                isMarkdown: true,
                message: MessageView(text: runMessage, files: []),
                questions: [
                    QuestionView(text: "连续几个预览的页眉看起来清爽吗？", options: [
                        OptionView(text: "清爽", recommended: true),
                        OptionView(text: "还是乱", recommended: false),
                    ]),
                ],
                selectOnly: false, single: true, annotatable: true
            )
        )
        let tokenMessage = """
        ```html preview
        <style>
        \(bannerStyle)
        .card { background: var(--card); border: 1px solid var(--border); color: var(--foreground); margin-top: 8px; padding: 8px; }
        </style>
        <button class="banner">Automatic banner</button>
        <div class="card">Message colours</div>
        ```

        ```html
        <style>\(bannerStyle)</style>
        <button class="banner">Manual banner</button>
        <p>Default document text</p>
        ```
        """
        let tokenFile = AssetRef(assetId: "asset-html-tokens", name: "tokens-demo.html",
                                 size: UInt64(htmlTokenDocument.utf8.count), mime: "text/html", isImage: false)
        let tokenReq = RequestView(
            id: "req-html-tokens", kind: "ask", createdAt: ms(now.addingTimeInterval(-40)),
            agent: AgentRef(kind: "cursor", label: "Cursor"),
            project: ProjectRef(key: "proj-humaninloop", name: "HumanInLoop"),
            sessionTitle: "HTML theme colours", source: "cursor", contentHash: "h-req-html-tokens",
            ask: AskView(
                isMarkdown: true, message: MessageView(text: tokenMessage, files: [tokenFile]),
                questions: [QuestionView(text: "Are all three banners blue?", options: [
                    OptionView(text: "Yes", recommended: true), OptionView(text: "No", recommended: false),
                ])],
                selectOnly: false, single: true, annotatable: true
            )
        )
        return items([
            (homeMacId, "Home MacBook Pro", req, true, -20),
            (homeMacId, "Home MacBook Pro", runReq, true, -30),
            (homeMacId, "Home MacBook Pro", tokenReq, true, -40),
        ], now: now)
    }

    static let inlineLinksSampleSource: String = {
        var lines: [String] = []
        for idx in 1...80 {
            switch idx {
            case 45: lines.append("pub fn compute_ref_key(canonical: &str) -> String {")
            case 46: lines.append("    let mut hasher = Sha256::new();")
            case 47: lines.append("    hasher.update(b\"askhuman.inline.ref\\0\");")
            case 48: lines.append("    hasher.update(canonical.as_bytes());")
            case 49: lines.append("    let digest = hasher.finalize();")
            case 50: lines.append("    base32_lower(&digest[..12])")
            case 51: lines.append("}")
            default:
                let num = String(format: "%02d", idx)
                lines.append("let line_\(num) = \"sample_source_line_\(num)\"; // inline asset preview")
            }
        }
        return lines.joined(separator: "\n") + "\n"
    }()

    /// Scenario exercising inline local code links (`#L45-L51`), inline images, and unavailable popovers.
    public static func inlineAssetsInbox(now: Date = Date()) -> [InboxItem] {
        let codeDest = "file:///Users/dev/HumanInLoop/src-tauri/src/inline_links.rs#L45-L51"
        let imgDest = "file:///Users/dev/HumanInLoop/docs/diagram.png"
        let dirDest = "file:///Users/dev/HumanInLoop/src-tauri/src"
        let missingDest = "file:///Users/dev/HumanInLoop/does-not-exist.rs"
        let bigDest = "file:///Users/dev/HumanInLoop/huge-model.bin"

        let message = """
        ## 远程内联资源联调

        请查看 [inline_links.rs#L45-L51](\(codeDest)) 的哈希计算实现，并核对下方架构图：

        ![架构预览图](\(imgDest))

        其它边界链接：[src-tauri/src](\(dirDest)) · [does-not-exist.rs](\(missingDest)) · [huge-model.bin](\(bigDest))
        """

        let codeKey = InlineRef.normalize(codeDest)!.refKey
        let imgKey = InlineRef.normalize(imgDest)!.refKey
        let dirKey = InlineRef.normalize(dirDest)!.refKey
        let missingKey = InlineRef.normalize(missingDest)!.refKey
        let bigKey = InlineRef.normalize(bigDest)!.refKey

        let req = RequestView(
            id: "req-inline-assets", kind: "ask", createdAt: ms(now.addingTimeInterval(-15)),
            agent: AgentRef(kind: "claude", label: "Claude Code"),
            project: ProjectRef(key: "proj-humaninloop", name: "HumanInLoop"),
            sessionTitle: "Inline Assets QA",
            source: "claude", contentHash: "h-req-inline-assets",
            ask: AskView(
                isMarkdown: true,
                message: MessageView(text: message, files: []),
                questions: [
                    QuestionView(text: "请确认所有内联链接、图片与提示弹窗均正常：", options: [
                        OptionView(text: "全部通过", recommended: true),
                        OptionView(text: "需要调整", recommended: false),
                    ]),
                ],
                selectOnly: false, single: true, annotatable: true
            ),
            inlineAssets: [
                InlineAssetRef(
                    refKeys: [codeKey],
                    status: .file,
                    asset: AssetRef(
                        assetId: "asset-inline-code", name: "inline_links.rs",
                        size: UInt64(inlineLinksSampleSource.utf8.count),
                        mime: "text/plain", isImage: false
                    )
                ),
                InlineAssetRef(
                    refKeys: [imgKey],
                    status: .file,
                    asset: AssetRef(
                        assetId: "asset-inline-img", name: "diagram.png",
                        size: 183_422, mime: "image/png", isImage: true, thumb: chartThumb
                    )
                ),
                InlineAssetRef(refKeys: [dirKey], status: .directory, asset: nil, name: "src"),
                InlineAssetRef(refKeys: [missingKey], status: .missing, asset: nil, name: "does-not-exist.rs"),
                InlineAssetRef(refKeys: [bigKey], status: .tooLarge, asset: nil, name: "huge-model.bin"),
            ]
        )
        return items([(homeMacId, "Home MacBook Pro", req, true, -15)], now: now)
    }
}

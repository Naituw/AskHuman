import Foundation
import CoreGraphics
import CoreText
import AHProtocol
import AHCore
import AHStore

// Sample content of the `find` scenario: a request, and a finished one, whose message, questions and attachments all say
// "lighthouse" a known number of times, so that a search of each kind of text can be checked against the count that
// ought to be found. The numbers are in the comments next to the texts.

extension MockData {
    /// The request of the `find` scenario.
    public static let findRequestId = "req-find"
    /// The finished request of the `find` scenario (in the History tab).
    public static let findHistoryRequestId = "req-find-old"
    /// The confirmation of the `find` scenario.
    public static let findConfirmRequestId = "req-find-confirm"
    /// The request of the `find` scenario whose message has an inline HTML preview in it.
    public static let findCardRequestId = "req-find-card"
    /// The request of the `find` scenario that has a session thread of earlier exchanges above it.
    public static let findThreadRequestId = "req-find-thread"
    public static let findThreadSessionKey = "claude:mock-find-session"

    /// The message: 6 hits ignoring the case (the heading, the audit, the bold word, the table header, the command in the code
    /// block, the last line), 3 of them with a capital L.
    private static let findMessage = """
    ## Lighthouse report

    The lighthouse audit finished: **Lighthouse** scored 92 on performance.

    | Page | lighthouse score |
    |:--|--:|
    | Home | 92 |
    | Pricing | 88 |

    ```bash
    npx lighthouse https://example.com --output html
    ```

    Details are in the attachments; the Lighthouse run took 41 s.
    """

    /// The attachments of the request, as the Mac describes them. None of their names has the word in it.
    private static let findAssets: [AssetRef] = [
        AssetRef(assetId: "asset-find-md", name: "report-notes.md", size: 380, mime: "text/markdown", isImage: false),
        AssetRef(assetId: "asset-find-txt", name: "build.log", size: 9_400, mime: "text/plain", isImage: false),
        AssetRef(assetId: "asset-find-html", name: "dashboard.html", size: 560, mime: "text/html", isImage: false),
        AssetRef(assetId: "asset-find-diff", name: "config.diff", size: 3_900, mime: "text/x-diff", isImage: false),
        AssetRef(assetId: "asset-find-pdf", name: "spec.pdf", size: 3_000, mime: "application/pdf", isImage: false),
        AssetRef(assetId: "asset-find-huge", name: "huge.log", size: 9_000_000, mime: "text/plain", isImage: false),
        AssetRef(assetId: "asset-find-locked", name: "locked.pdf", size: 1_500, mime: "application/pdf", isImage: false),
        AssetRef(assetId: "asset-find-bin", name: "capture.bin", size: 64, mime: "application/octet-stream", isImage: false),
    ]

    /// The request: a message, two questions (3 hits between them: the first question and its first option, and the second
    /// question), and the attachments.
    public static func findAsk(now: Date = Date()) -> RequestView {
        RequestView(
            id: findRequestId, kind: "ask", createdAt: ms(now.addingTimeInterval(-40)), agent: AgentRef(kind: "cursor", label: "Cursor"),
            project: ProjectRef(key: "proj-humaninloop", name: "HumanInLoop"), sessionTitle: "Check the audit",
            source: "cursor", contentHash: "h-find",
            ask: AskView(
                isMarkdown: true,
                message: MessageView(text: findMessage, files: findAssets),
                questions: [
                    QuestionView(text: "Ship the lighthouse fixes now?", options: [
                        OptionView(text: "Yes, ship the lighthouse fixes", recommended: true),
                        OptionView(text: "Later", recommended: false),
                    ]),
                    QuestionView(text: "Which **Lighthouse** category first?", options: [
                        OptionView(text: "Performance", recommended: false),
                        OptionView(text: "Accessibility", recommended: false),
                        OptionView(text: "Best practices", recommended: false),
                    ]),
                ],
                selectOnly: true, single: true
            )
        )
    }

    /// A request with 5 hits, in this order: the sentence before the inline HTML preview, the heading and the paragraph in
    /// the preview (a page of its own, in a frame), the sentence after it, and the question.
    public static func findCard(now: Date = Date()) -> RequestView {
        let card = "<!doctype html><html><body style=\"font-family: -apple-system, sans-serif\">"
            + "<h1>Lighthouse card</h1><p>The lighthouse inside the card.</p></body></html>"
        return RequestView(
            id: findCardRequestId, kind: "ask", createdAt: ms(now.addingTimeInterval(-60)),
            agent: AgentRef(kind: "cursor", label: "Cursor"),
            project: ProjectRef(key: "proj-humaninloop", name: "HumanInLoop"), sessionTitle: "Preview the audit",
            source: "cursor", contentHash: "h-find-card",
            ask: AskView(
                isMarkdown: true,
                message: MessageView(
                    text: "The lighthouse card is below.\n\n```html preview\n\(card)\n```\n\nBack in the message: lighthouse again.",
                    files: []
                ),
                questions: [
                    QuestionView(text: "Open the lighthouse card?", options: [
                        OptionView(text: "Open it", recommended: false),
                        OptionView(text: "Later", recommended: false),
                    ]),
                ],
                selectOnly: true, single: true
            )
        )
    }

    /// A request with 2 hits (its message and its question), under a thread of two earlier exchanges that have 2 and 1 more
    /// once they are opened (a card that is closed shows a few lines of its message and is not searched).
    public static func findThread(now: Date = Date()) -> RequestView {
        var view = sessionHistoryAsk(
            id: findThreadRequestId, key: findThreadSessionKey, title: "Follow the audit",
            message: "The lighthouse follow-up is ready.", now: now
        )
        view.ask?.questions = [
            QuestionView(text: "Open the lighthouse follow-up?", options: [
                OptionView(text: "Open it", recommended: true),
                OptionView(text: "Later", recommended: false),
            ]),
        ]
        return view
    }

    /// The earlier exchanges of that session, newest first.
    public static func findThreadExchanges(now: Date = Date()) -> [SessionExchange] {
        [
            SessionExchange(
                id: "ex-find-2", at: ms(now) - 3_600_000, channel: "popup", markdown: true,
                message: "The **lighthouse** run finished.",
                qs: [SessionQuestion(text: "Fix the lighthouse findings first?", selected: ["Yes, fix them"])]
            ),
            SessionExchange(
                id: "ex-find-1", at: ms(now) - 7_200_000, channel: "popup", markdown: true,
                message: "The audit is queued.",
                qs: [SessionQuestion(text: "Which lighthouse category?", selected: ["Performance"])]
            ),
        ]
    }

    /// A confirmation with 4 hits: the title, the value of a field, the command in the body (which is shown instead of the
    /// summary) and the label of a choice.
    public static func findConfirm(now: Date = Date()) -> RequestView {
        RequestView(
            id: findConfirmRequestId, kind: "confirm", createdAt: ms(now.addingTimeInterval(-50)),
            agent: AgentRef(kind: "claude", label: "Claude"),
            project: ProjectRef(key: "proj-humaninloop", name: "HumanInLoop"), sessionTitle: "Run the audit",
            source: "claude", contentHash: "h-find-confirm",
            confirm: ConfirmView(
                title: "Allow lighthouse to run?",
                context: [ConfirmFieldView(id: "tool", label: "Tool", value: "lighthouse CLI", kind: "text")],
                detail: ConfirmDetailView(
                    summary: "lighthouse https://example.com",
                    bodyMd: "```bash\nlighthouse https://example.com\n```\n\nThe run needs the network."
                ),
                choices: [
                    ConfirmChoiceView(wireIndex: 0, label: "Allow lighthouse", description: "Run it once", role: "primary", recommended: true),
                    ConfirmChoiceView(wireIndex: 2, label: "Deny", description: "Tell the Agent not to", role: "danger", recommended: false),
                ],
                defaultIndex: nil, input: nil, dismissIndex: 2, submitLabel: "Submit",
                expiresAt: ms(now.addingTimeInterval(540))
            )
        )
    }

    public static func findOnly(now: Date = Date()) -> [InboxItem] {
        items([
            (homeMacId, "Home MacBook Pro", findAsk(now: now), true, -40),
            (homeMacId, "Home MacBook Pro", findConfirm(now: now), true, -50),
            (homeMacId, "Home MacBook Pro", findCard(now: now), true, -60),
            (homeMacId, "Home MacBook Pro", findThread(now: now), true, -70),
        ], now: now)
    }

    /// A finished request: its message has 2 hits (the bold word and the report), its question 1, its second option 1, and
    /// the answer this phone sent 1: 5 in all, apart from the title of its session, which the page does not search.
    public static func findHistoryEntry(now: Date = Date()) -> HistoryEntry {
        let old = RequestView(
            id: findHistoryRequestId, kind: "ask", createdAt: ms(now.addingTimeInterval(-7_200)),
            agent: AgentRef(kind: "claude", label: "Claude"), project: ProjectRef(key: "proj-relay", name: "relay"),
            sessionTitle: "The audit", source: "claude", contentHash: "h-find-old",
            ask: AskView(
                isMarkdown: true,
                message: MessageView(text: "The **Lighthouse** audit is done. Open the lighthouse report?", files: []),
                questions: [QuestionView(text: "Open the lighthouse report?", options: [
                    OptionView(text: "Open it", recommended: true), OptionView(text: "Skip the lighthouse step", recommended: false),
                ])],
                selectOnly: false, single: true
            )
        )
        return HistoryEntry(
            id: CachedRequest.key(homeMacId, old.id), macId: homeMacId, macName: "Home MacBook Pro", request: old,
            outcome: .answered, answers: [AnswerItem(q: 0, sel: [0], text: "lighthouse looks fine")],
            receivedAt: now.addingTimeInterval(-7_200), finishedAt: now.addingTimeInterval(-7_140)
        )
    }

    // MARK: the files

    /// What the Mac sends of an attachment of the `find` scenario (`MockData.contents(of:)` asks here first).
    static func findContents(of asset: AssetRef) -> Data? {
        switch asset.assetId {
        case "asset-find-md":
            // 6 hits: two in the first paragraph, two in the list (one in capitals), one in the quote and one in the code.
            return Data("""
            # Notes

            The lighthouse score improved. Lighthouse reports **3** wins:

            - first lighthouse win
            - second win
            - third LIGHTHOUSE win

            > quoted lighthouse

            ```text
            lighthouse --version
            ```
            """.utf8)
        case "asset-find-txt":
            // 4 hits: three in the first lines, one in the last line, which is a screen or more down.
            var lines = [
                "[10:00:01] starting lighthouse run",
                "[10:00:02] Lighthouse: loading https://example.com/",
                "[10:00:05] performance: 92",
                "[10:00:06] done in 5s (lighthouse 11.4.0)",
            ]
            for step in 1...300 { lines.append("[10:\(String(format: "%02d", step % 60)):00] step \(step) ok") }
            lines.append("[11:00:00] last lighthouse line")
            return Data(lines.joined(separator: "\n").utf8)
        case "asset-find-html":
            return Data(findDashboard.utf8)
        case "asset-find-diff":
            // 5 hits: the two file names, the two `extends` lines, and the one far down.
            var lines = [
                "--- a/lighthouse.config.js",
                "+++ b/lighthouse.config.js",
                "@@ -1,4 +1,5 @@",
                " module.exports = {",
                "-  extends: 'lighthouse:default',",
                "+  extends: 'lighthouse:default',",
                "+  settings: { onlyCategories: ['performance'] },",
                " };",
            ]
            for step in 1...120 { lines.append(" // filler line \(step) keeps the next hunk far away") }
            lines += ["@@ -130,3 +131,3 @@", "-  budget: 80,", "+  budget: 90, // raise the lighthouse budget", " };"]
            return Data(lines.joined(separator: "\n").utf8)
        case "asset-find-pdf":
            return findPDF()
        case "asset-find-locked":
            return findPDF(password: "secret")
        case "asset-find-huge":
            return findHuge()
        case "asset-find-bin":
            // A file the system viewer shows: it is not text, so the viewer has no search.
            return Data((0..<64).map { UInt8(truncatingIfNeeded: $0 &* 37) })
        default:
            return nil
        }
    }

    /// The HTML attachment, which has 3 hits in what it shows (the heading, the first paragraph, a paragraph that is a screen
    /// down) and 5 in its source (the title, the comment in the script and those three).
    private static let findDashboard = """
    <!doctype html>
    <html><head><meta charset="utf-8"><title>lighthouse dashboard</title>
    <meta name="viewport" content="width=device-width, initial-scale=1">
    <style>body{font-family:-apple-system,sans-serif;margin:16px}</style></head>
    <body>
    <h1>Lighthouse dashboard</h1>
    <p>Latest lighthouse run: <b>92</b></p>
    <div style="height:1400px;background:#eef"></div>
    <p id="far">The far lighthouse paragraph.</p>
    <script>/* lighthouse in a script is not text */</script>
    </body></html>
    """

    /// About 9 MB of log lines, with the word in 3 of them: near the start, in the middle and near the end. The size is just
    /// inside the limit up to which the phone shows a source whole.
    private static func findHuge() -> Data {
        var text = ""
        text.reserveCapacity(9_100_000)
        let count = 135_000
        for line in 0..<count {
            switch line {
            case 100: text += "2026-12-10T10:00:00Z INFO worker-0100 lighthouse started\n"
            case count / 2: text += "2026-12-10T10:30:00Z INFO worker-mid lighthouse halfway\n"
            case count - 100: text += "2026-12-10T11:00:00Z INFO worker-end lighthouse finished\n"
            default: text += "2026-12-10T10:00:00Z INFO worker-\(line % 9_999) processed batch \(line) ok ......\n"
            }
        }
        return Data(text.utf8)
    }

    /// A PDF of three pages with 3 hits: two on the first (the title and a line), one on the third. With a `password` the file
    /// asks for it before it shows a page.
    private static func findPDF(password: String? = nil) -> Data {
        let pages: [[String]] = [
            ["Lighthouse specification", "Budget: lighthouse score above 90."],
            ["Appendix A", "Nothing about the audit here."],
            ["Appendix B", "Flags for lighthouse runs."],
        ]
        let data = NSMutableData()
        var box = CGRect(x: 0, y: 0, width: 612, height: 792)
        let info = password.map { [kCGPDFContextUserPassword as String: $0, kCGPDFContextOwnerPassword as String: $0] as CFDictionary }
        guard let consumer = CGDataConsumer(data: data as CFMutableData),
              let context = CGContext(consumer: consumer, mediaBox: &box, info) else { return Data() }
        let font = CTFontCreateWithName("Helvetica" as CFString, 22, nil)
        for lines in pages {
            context.beginPDFPage(nil)
            for (index, text) in lines.enumerated() {
                let attributed = NSAttributedString(string: text, attributes: [NSAttributedString.Key(kCTFontAttributeName as String): font])
                let line = CTLineCreateWithAttributedString(attributed)
                context.textPosition = CGPoint(x: 72, y: 700 - CGFloat(index) * 40)
                CTLineDraw(line, context)
            }
            context.endPDFPage()
        }
        context.closePDF()
        return data as Data
    }
}

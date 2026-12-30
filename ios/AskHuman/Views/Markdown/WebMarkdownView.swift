import SwiftUI
import AHCore
import AHMarkdown

/// The Markdown body of a request, drawn by a web page that runs the same engine as the Mac popup
/// (markdown-it, and Mermaid for diagrams), so that the same text looks the same on both. One view is
/// one page. A grouped visit reserves web views for at most four messages.
///
/// The page is an optimisation of looks, never a requirement: when it cannot be used (it does not load,
/// its process keeps dying, or `-AHWebMarkdown NO` was given) the native renderer draws the text and the
/// screen works as before.
@MainActor
struct WebMarkdownView: View {
    let text: String
    /// Called once, when the text has been laid out for the first time (after any diagram was drawn), or
    /// when the native renderer took over. The height of the text is known from then on.
    var onSettled: () -> Void = {}
    /// Set for the message of a request that takes notes: the page then lets a passage be selected and written on,
    /// and draws the notes of the form. Without it the page only shows its text. The native renderer, which takes
    /// over when the page cannot be used, takes no notes: the ones the form has stay, and are sent.
    var notes: MessageNotes?

    @Environment(\.inlineFiles) private var inlineFiles
    @State private var imageViewport: CGRect = .zero
    @Environment(\.launchOptions) private var launch
    @Environment(\.dynamicTypeSize) private var typeSize
    @Environment(LinkPresenter.self) private var links
    @Environment(\.todoRefs) private var todoRefs
    @Environment(\.agentRefContext) private var agentRefContext
    @Environment(AppStore.self) private var store: AppStore?
    @State private var height: CGFloat
    @State private var phase = WebPhase.loading
    @State private var settled = false
    /// Enabled only after the initial `.loading -> .shown` frame commits so first measurement snaps.
    @State private var animateHeight = false
    /// The page has been starting for a while (web content takes a moment the first time).
    @State private var impatient = false

    init(text: String, onSettled: @escaping () -> Void = {}, notes: MessageNotes? = nil) {
        self.text = text
        self.onSettled = onSettled
        self.notes = notes
        // A text seen before starts at the height it had, so that coming back to it does not jump.
        _height = State(initialValue: WebHeights.value(for: text) ?? WebHeights.placeholder)
    }

    private var allowsInlineHtmlAnnotations: Bool {
        guard let notes, notes.attachmentAssetId == nil, let store,
              let item = store.item(id: notes.composer.key) else { return false }
        return store.allowsHtmlAnnotations(item)
    }

    private var inlineHtmlAnnotationCounts: [String: Int] {
        guard let notes, notes.attachmentAssetId == nil else { return [:] }
        var counts: [String: Int] = [:]
        for group in notes.composer.attachmentAnnotations {
            if case let .html(.inlineHtml(idx, _), _, entries) = group, !entries.isEmpty {
                counts[String(idx)] = entries.count
            }
        }
        return counts
    }

    private var resolvedAgentRefs: AgentRefs? {
        guard let context = agentRefContext else { return nil }
        guard context.hasAgentSidecars || AgentRefLink.mayContain(text) else { return nil }
        let live = store?.agentItems(filter: .mac(context.macId)) ?? []
        return AgentRefs(macId: context.macId, refs: context.refs, liveAgents: live)
    }

    var body: some View {
        let agentRefs = resolvedAgentRefs
        let webAgentRefs = agentRefs?.webEntries(for: text) ?? [:]
        Group {
            if launch.webMarkdown, phase != .failed {
                // (Read here, in the body, so that a note written or a passage chosen draws the view again.)
                WebPage(
                    text: text, typeSize: typeSize, timeout: launch.webTimeout, height: $height, phase: $phase,
                    onLink: { [todoRefs, agentRefs] in links.tapped($0, todoRefs: todoRefs, agentRefs: agentRefs) }, onSettled: settle,
                    imageViewport: imageViewport, notes: notes, noteList: notes?.pageNotes ?? [], pending: notes?.host.pending,
                    allowsHtmlAnnotations: allowsInlineHtmlAnnotations,
                    htmlAnnotationCounts: inlineHtmlAnnotationCounts,
                    todoRefs: todoRefs?.words ?? [:],
                    agentRefs: webAgentRefs
                )
                // Scope the fade to opacity alone so phase changes never animate the outer frame height.
                .opacity(phase == .loading ? 0 : 1)
                .animation(.easeOut(duration: 0.12), value: phase)
                .frame(height: height)
                // The native scroll view clips a web view as tall as the entire document.
                .onGeometryChange(for: CGRect.self) { proxy in
                    guard inlineFiles?.projectFileLinks == true else { return .zero }
                    return proxy.bounds(of: .scrollView) ?? .zero
                } action: { imageViewport = $0 }
                .animation(animateHeight ? .easeInOut(duration: 0.2) : nil, value: height)
                .onAppear {
                    if phase == .loading, let cached = WebHeights.value(for: text, typeSize: typeSize) {
                        height = cached
                    }
                }
                .overlay(alignment: .topLeading) {
                    if phase == .loading, impatient {
                        ProgressView().controlSize(.small).transition(.opacity)
                    }
                }
                .task(id: phase) {
                    if phase == .shown {
                        impatient = false
                        // Defer enabling height animation past the initial reveal commit.
                        await Task.yield()
                        if !Task.isCancelled, phase == .shown { animateHeight = true }
                        return
                    }
                    animateHeight = false
                    // A page that is quick to start never shows the spinner; a slow one does not leave an empty card.
                    guard phase == .loading else { impatient = false; return }
                    try? await Task.sleep(for: .milliseconds(600))
                    if !Task.isCancelled { impatient = true }
                }
            } else {
                MarkdownView(text: text)
                    .onAppear(perform: settle)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .modifier(WideBlockPresentation())
    }

    private func settle() {
        guard !settled else { return }
        settled = true
        onSettled()
    }
}

/// How far the page is.
enum WebPhase: Equatable {
    /// Not drawn yet: the page is invisible and keeps the height it had last time (or a line's worth).
    case loading
    /// The text is on the page.
    case shown
    /// The page cannot be used: the native renderer draws the text instead.
    case failed
}

/// The heights the pages reported, by text.
@MainActor
enum WebHeights {
    static let placeholder: CGFloat = 24
    /// The most a page may claim; a script that reports more is not believed.
    static let limit: CGFloat = 20000

    private static var values: [Int: CGFloat] = [:]

    private static func key(_ text: String, typeSize: DynamicTypeSize?) -> Int {
        var hasher = Hasher()
        hasher.combine(text)
        if let typeSize { hasher.combine(typeSize) }
        return hasher.finalize()
    }

    static func value(for text: String, typeSize: DynamicTypeSize? = nil) -> CGFloat? {
        values[key(text, typeSize: typeSize)] ?? values[key(text, typeSize: nil)]
    }

    static func store(_ height: CGFloat, text: String, typeSize: DynamicTypeSize? = nil) {
        if values.count > 200 { values.removeAll() }
        values[key(text, typeSize: typeSize)] = height
        values[key(text, typeSize: nil)] = height
    }
}

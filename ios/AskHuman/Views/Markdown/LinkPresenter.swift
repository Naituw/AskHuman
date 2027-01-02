import SwiftUI
import AHCore
import AHMarkdown

/// Links in messages: what happens when one is tapped, whichever renderer drew it. `LinkPolicy` decides, so that the
/// web page and the native text treat a link alike (docs/specs/ios-web-markdown.md W7).
@MainActor
@Observable
final class LinkPresenter {
    /// Called when a link was handed to the system and no app took it. (Set by `RootView`, which can tell the person.)
    @ObservationIgnored var onUnopened: ((URL) -> Void)?
    /// Called to open the page of a todo a message links to: the Mac it is on, and its id. (Set by `RootView`, which has
    /// the store the page is made of.)
    @ObservationIgnored var onTodo: ((_ macId: String, _ todoId: String) -> Void)?
    /// Called to open the native `AgentDetailScreen` for a referenced Agent session (`macId`, canonical `agentKey`).
    @ObservationIgnored var onAgent: ((_ macId: String, _ agentKey: String) -> Void)?
    /// Called when an unavailable (`gone` or `ambiguous`) inline Agent reference is tapped.
    @ObservationIgnored var onAgentUnavailable: ((_ ambiguous: Bool) -> Void)?

    @ObservationIgnored var onLocalPreview: ((URL, String?) -> Void)?

    /// Called by the native renderer: SwiftUI asks what to do with a link of its text. `todoRefs` and `agentRefs` are
    /// what the message being drawn knows of the todos and Agent sessions it links to.
    func request(_ url: URL, todoRefs: TodoRefs? = nil, agentRefs: AgentRefs? = nil) -> OpenURLAction.Result {
        switch LinkPolicy.action(for: url) {
        case .system:
            return .systemAction
        case .ignore:
            return .handled
        case .todo(let id):
            openTodo(id, in: todoRefs)
            return .handled
        case .agent(let target):
            openAgent(target, in: agentRefs)
            return .handled
        case .browser, .app:
            ask(url, in: todoRefs)
            return .handled
        }
    }

    /// Called by the web page's coordinator: a link was tapped on a body it drew.
    func tapped(_ url: URL, todoRefs: TodoRefs? = nil, agentRefs: AgentRefs? = nil) {
        switch LinkPolicy.action(for: url) {
        case .system: UIApplication.shared.open(url)
        case .todo(let id): openTodo(id, in: todoRefs)
        case .agent(let target): openAgent(target, in: agentRefs)
        case .browser, .app: ask(url, in: todoRefs)
        case .ignore: break
        }
    }

    /// A todo opens inside the app, on the Mac the message came from. A link seen where no Mac is known (it is never
    /// handed to the system: no other app is meant to open it) does nothing.
    private func openTodo(_ id: String, in refs: TodoRefs?) {
        guard let refs else { return }
        onTodo?(refs.macId, id)
    }

    /// An inline Agent reference navigates inside the app when it uniquely resolves to a live or retained session;
    /// `gone` and `ambiguous` references never leave the app and never jump to an unintended session.
    private func openAgent(_ target: AgentRefLink.Target, in refs: AgentRefs?) {
        guard let refs else { return }
        let entry = refs.resolve(target)
        if entry.isTappable, let resolvedId = entry.resolvedId {
            onAgent?(refs.macId, resolvedId)
        } else {
            onAgentUnavailable?(entry.ambiguous)
        }
    }

    /// Shows what the link is, and where it goes, before it is followed.
    private func ask(_ url: URL, in refs: TodoRefs?) {
        if LinkPolicy.action(for: url) == .browser, LocalPreviewTarget.isLoopback(url) {
            onLocalPreview?(url, refs?.macId)
            return
        }
        let anchor = LastTouch.shared.recent()
        if LinkPolicy.action(for: url) == .browser {
            let domain = url.host() ?? url.absoluteString
            LinkPrompt.ask(
                title: String(localized: "Open this link?"), message: url.absoluteString,
                open: String(localized: "Open \(domain)"), near: anchor
            ) { LinkPrompt.showBrowser(url) }
        } else {
            LinkPrompt.ask(
                title: String(localized: "Open in another app?"), message: url.absoluteString,
                open: String(localized: "Open"), near: anchor
            ) { [weak self] in self?.open(url) }
        }
    }

    /// Hands the address to the system, which gives it to the app that has claimed its scheme. (`canOpenURL` is not
    /// asked first: it only answers for schemes the app has declared in advance, and a link can be to any.)
    private func open(_ url: URL) {
        UIApplication.shared.open(url, options: [:]) { [weak self] opened in
            if !opened { self?.onUnopened?(url) }
        }
    }
}

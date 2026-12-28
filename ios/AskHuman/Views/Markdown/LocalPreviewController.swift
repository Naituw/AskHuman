import AHCore
import UIKit
import WebKit

/// A page owns its proxy, data store and per-port decisions. None are shared with message rendering.
@MainActor
final class LocalPreviewController: UIViewController, WKNavigationDelegate {
    private let target: LocalPreviewTarget
    private let mac: MacState
    private let backend: RemoteBackend
    private var session: Task<Void, Never>?
    private var proxy: LocalWebProxy?
    private var web: WKWebView?
    private var decisions: [UInt16: Bool] = [:]
    private var waiting: [UInt16: [CheckedContinuation<Bool, Never>]] = [:]
    private var prompt: UIAlertController?
    private let heading = UILabel()
    private let subtitle = UILabel()
    private var brokerBytes: Int?

    static func confirm(_ url: URL, target: LocalPreviewTarget, mac: MacState, backend: RemoteBackend) {
        LinkPrompt.ask(
            title: String(localized: "Open port \(String(target.port)) on \(mac.name)?"),
            message: url.absoluteString, open: String(localized: "Open"), near: LastTouch.shared.recent()
        ) {
            let page = LocalPreviewController(target: target, mac: mac, backend: backend)
            LinkPrompt.top()?.present(UINavigationController(rootViewController: page), animated: true)
        }
    }

    private init(target: LocalPreviewTarget, mac: MacState, backend: RemoteBackend) {
        self.target = target
        self.mac = mac
        self.backend = backend
        super.init(nibName: nil, bundle: nil)
        decisions[target.port] = true
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        navigationItem.leftBarButtonItem = UIBarButtonItem(systemItem: .close, primaryAction: UIAction { [weak self] _ in
            self?.dismiss(animated: true)
        })
        navigationItem.leftBarButtonItem?.accessibilityIdentifier = "local-preview-close"
        navigationItem.leftBarButtonItem?.accessibilityLabel = String(localized: "Close")
        heading.font = .preferredFont(forTextStyle: .subheadline)
        heading.text = "localhost:\(target.port)"
        subtitle.font = .preferredFont(forTextStyle: .caption2)
        subtitle.textColor = .secondaryLabel
        subtitle.adjustsFontSizeToFitWidth = true
        let stack = UIStackView(arrangedSubviews: [heading, subtitle])
        stack.axis = .vertical
        stack.alignment = .center
        navigationItem.titleView = stack
        connect(broker: false)
    }

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        if isBeingDismissed || navigationController?.isBeingDismissed == true { disconnect() }
    }

    private func disconnect() {
        session?.cancel()
        session = nil
        proxy?.stop()
        proxy = nil
        web?.navigationDelegate = nil
        web?.stopLoading()
        web?.removeFromSuperview()
        web = nil
        navigationItem.rightBarButtonItems = nil
        prompt?.dismiss(animated: false)
        prompt = nil
        for group in waiting.values { for answer in group { answer.resume(returning: false) } }
        waiting.removeAll()
    }

    private func connect(broker: Bool) {
        disconnect()
        brokerBytes = broker ? 0 : nil
        heading.text = "localhost:\(target.port)"
        subtitle.text = mac.name
        var loading = UIContentUnavailableConfiguration.loading()
        loading.text = String(localized: "Connecting…")
        contentUnavailableConfiguration = loading
        session = Task { [weak self, backend, mac] in
            do {
                let channel = try await backend.openLocalPreview(macId: mac.id, broker: broker)
                defer { Task { await channel.close() } }
                for await event in channel.events {
                    guard !Task.isCancelled, let self else { return }
                    switch event {
                    case .ready:
                        let proxy = try LocalWebProxy(channel: channel) { [weak self] port in
                            await self?.authorize(port) ?? false
                        }
                        self.proxy = proxy
                        proxy.start { [weak self, weak proxy] port in
                            guard let self, let proxy, self.proxy === proxy else { return }
                            self.display(port, password: proxy.password)
                        }
                    case .data(let batch): try await self.proxy?.receive(batch)
                    case .usage(let count):
                        self.brokerBytes = count
                        self.updateSubtitle()
                    }
                }
                if !Task.isCancelled { self?.failed(String(localized: "Preview disconnected")) }
            } catch LocalPreviewError.noDirectPath {
                guard !Task.isCancelled else { return }
                self?.failed(String(localized: "No direct connection"), offerBroker: true)
            } catch LocalPreviewError.unsupported {
                guard !Task.isCancelled else { return }
                self?.failed(String(localized: "Update AskHuman on the origin device to preview local pages."))
            } catch {
                guard !Task.isCancelled else { return }
                self?.failed(String(localized: "Cannot connect to the device"))
            }
        }
    }

    private func updateSubtitle() {
        let route = brokerBytes.map { "Broker ≈ " + ByteCountFormatter.string(fromByteCount: Int64($0), countStyle: .file) }
            ?? String(localized: "Direct connection")
        subtitle.text = "\(mac.name) · \(route)"
    }

    private func failed(_ message: String, offerBroker: Bool = false) {
        disconnect()
        var state = UIContentUnavailableConfiguration.empty()
        state.image = UIImage(systemName: "network.slash")
        state.text = message
        state.button = .bordered()
        state.button.title = String(localized: "Try again")
        state.buttonProperties.primaryAction = UIAction { [weak self] _ in self?.connect(broker: false) }
        if offerBroker && !mac.isDirectMode {
            state.secondaryText = String(localized: "Check Local Network access and your connection. Using the broker counts page traffic and live updates toward your quota.")
            state.secondaryButton = .plain()
            state.secondaryButton.title = String(localized: "Use broker for this preview")
            state.secondaryButtonProperties.primaryAction = UIAction { [weak self] _ in self?.connect(broker: true) }
        }
        contentUnavailableConfiguration = state
    }

    private func authorize(_ port: UInt16) async -> Bool {
        if let allowed = decisions[port] { return allowed }
        return await withCheckedContinuation { continuation in
            waiting[port, default: []].append(continuation)
            askNextPort()
        }
    }

    private func askNextPort() {
        guard prompt == nil, let port = waiting.keys.first else { return }
        let alert = UIAlertController(
            title: String(localized: "Allow port \(String(port)) on \(mac.name)?"),
            message: String(localized: "This page wants to access another local service. Your choice lasts until you close the preview."),
            preferredStyle: .alert
        )
        for allowed in [false, true] {
            let label = allowed ? String(localized: "Allow") : String(localized: "Don’t allow")
            alert.addAction(UIAlertAction(title: label, style: allowed ? .default : .cancel) { [weak self] _ in
                guard let self else { return }
                decisions[port] = allowed
                let group = waiting.removeValue(forKey: port) ?? []
                for answer in group { answer.resume(returning: allowed) }
                prompt = nil
                askNextPort()
            })
        }
        prompt = alert
        present(alert, animated: true)
    }

    private func display(_ port: UInt16, password: String) {
        // Bare localhost and numeric loopback subresources bypass CONNECT on physical iOS and would reach the phone.
        let filters = [#"127\\."#, #"\\[::1\\]"#, #"localhost\\."#, #"localhost:"#, #"localhost/"#, #"localhost$"#]
        let rules = "[" + filters.map { host in
            #"{"trigger":{"url-filter":"^[a-z]+://([^/]*@)?\#(host)"},"action":{"type":"block"}}"#
        }.joined(separator: ",") + "]"
        WKContentRuleListStore.default().compileContentRuleList(forIdentifier: "AskHuman.localPreview", encodedContentRuleList: rules) {
            [weak self] list, _ in
            guard let self, self.proxy?.password == password else { return }
            guard let list else { self.failed(String(localized: "Cannot prepare this preview")); return }
            let config = WKWebViewConfiguration()
            config.websiteDataStore = .nonPersistent()
            AHSetPreviewProxy(config.websiteDataStore, String(port), password)
            config.userContentController.add(list)
            let browser = WKWebView(frame: .zero, configuration: config)
            browser.navigationDelegate = self
            browser.allowsBackForwardNavigationGestures = true
            browser.translatesAutoresizingMaskIntoConstraints = false
            self.view.addSubview(browser)
            NSLayoutConstraint.activate([
                browser.topAnchor.constraint(equalTo: self.view.safeAreaLayoutGuide.topAnchor),
                browser.leadingAnchor.constraint(equalTo: self.view.leadingAnchor),
                browser.trailingAnchor.constraint(equalTo: self.view.trailingAnchor),
                browser.bottomAnchor.constraint(equalTo: self.view.bottomAnchor)
            ])
            self.web = browser
            self.contentUnavailableConfiguration = nil
            self.updateSubtitle()
            self.navigationItem.rightBarButtonItems = [
                UIBarButtonItem(systemItem: .refresh, primaryAction: UIAction { [weak browser] _ in browser?.reload() }),
                UIBarButtonItem(image: UIImage(systemName: "chevron.backward"), primaryAction: UIAction { [weak browser] _ in browser?.goBack() })
            ]
            self.navigationItem.rightBarButtonItems?.last?.isEnabled = false
            browser.load(URLRequest(url: self.target.url))
        }
    }

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                 decisionHandler: @escaping @MainActor @Sendable (WKNavigationActionPolicy) -> Void) {
        guard action.targetFrame?.isMainFrame != false, let url = action.request.url else {
            decisionHandler(.allow)
            return
        }
        if let next = LocalPreviewTarget(url) {
            if url.host()?.lowercased() == LocalPreviewTarget.proxyHost, action.targetFrame != nil {
                decisionHandler(.allow)
            } else {
                decisionHandler(.cancel)
                var request = action.request
                request.url = next.url
                webView.load(request)
            }
            return
        }
        decisionHandler(.cancel)
        if action.navigationType == .linkActivated, ["http", "https"].contains(url.scheme), !LocalPreviewTarget.isLoopback(url) {
            LinkPrompt.ask(title: String(localized: "Open this link?"), message: url.absoluteString,
                           open: String(localized: "Open"), near: LastTouch.shared.recent()) { LinkPrompt.showBrowser(url) }
        }
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        if let url = webView.url, let local = LocalPreviewTarget(url) { heading.text = "localhost:\(local.port)" }
        navigationItem.rightBarButtonItems?.last?.isEnabled = webView.canGoBack
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        if (error as NSError).code != NSURLErrorCancelled { failed(error.localizedDescription) }
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        self.webView(webView, didFailProvisionalNavigation: navigation, withError: error)
    }
}

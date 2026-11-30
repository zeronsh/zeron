import Network
import SafariServices
import UIKit
import WebKit

/// A `localhost` page of the computer running the chat, in an in-app
/// browser (plan §14 "Localhost trên mobile").
///
/// The page is never loaded from the phone's own loopback. The core rewrites
/// the link to the owning device's preview service
/// (`<device>.<project>.localhost:<proxy port>`) and the phone's own HTTP
/// CONNECT proxy on 127.0.0.1 carries it to that computer over a direct
/// connection. The webview has a store of its own (nothing persists, nothing
/// is shared with Safari) and only the preview hostnames are routed through
/// the proxy, with no failover: if the proxy is down the load fails rather
/// than going out another way.
///
/// The proxy's port is the core's to choose and can change (the OS takes the
/// listener while the app is suspended); `previewTarget` is asked again when
/// the screen returns to the foreground, when the network changes, on a
/// light timer while it is open, and whenever a load fails to connect.
final class PreviewViewController: UIViewController {
    private enum State: Equatable {
        /// Waiting for the core (device offline / direct connections not
        /// ready — not final for a few seconds).
        case connecting
        case loading
        case loaded
        /// `fromAsk`: the core said so (it may change on its own, so the
        /// timer keeps asking); otherwise a load failed.
        case failed(PreviewFailure, fromAsk: Bool)
    }

    private let app: AppModel
    private let chatId: String
    private let resolver: PreviewResolver
    private let delays: [TimeInterval]
    /// The port of the link that opened the screen: what the address bar
    /// shows for the preview host.
    private let primaryPort: UInt16
    /// The loopback port the link named, by (lowercase) preview hostname: what
    /// the address bar shows and Copy Link writes. Learned when a navigation
    /// to `localhost:<port>` loads; a hostname reached from inside a page
    /// has none.
    private var ports: [String: UInt16] = [:]
    /// The port of the link now being asked for, for `NoService`'s words and
    /// for `ports` once its host is known.
    private var askedPort: UInt16?

    /// What `previewTarget` is asked next: the link as written, then the page
    /// the webview is on.
    private var logicalURL: String
    private var state: State = .connecting { didSet { render() } }
    /// Not-final answers so far in this navigation (the core's "offline" is
    /// retried before it is shown).
    private var attempt = 0
    /// Bumped by every new navigation so a retry scheduled for an older one
    /// does nothing.
    private var generation = 0
    private var hasCommitted = false
    private var configuredPort: UInt16?
    /// Preview hostnames of the proxy's `matchDomains` (lowercase).
    private var hostnames: [String] = []
    private var failuresAtLoad: UInt64 = 0

    private let store = WKWebsiteDataStore.nonPersistent()
    private let webView: WKWebView
    private let progress = UIProgressView(progressViewStyle: .bar)
    private let address = AddressField()
    private let overlay = UIView()
    private let spinner = UIActivityIndicatorView(style: .large)
    private let icon = UIImageView()
    private let titleLabel = UILabel()
    private let detailLabel = UILabel()
    private let retryButton = UIButton(type: .system)
    private var backItem: UIBarButtonItem!
    private var forwardItem: UIBarButtonItem!
    private var reloadItem: UIBarButtonItem!
    private var observers: [NSKeyValueObservation] = []
    private var timer: Timer?
    private var pathMonitor: NWPathMonitor?
    private var sawFirstPath = false
    private var activeObserver: NSObjectProtocol?

    init(app: AppModel, chatId: String, url: String, port: UInt16, resolver: PreviewResolver) {
        self.app = app
        self.chatId = chatId
        self.logicalURL = url
        self.primaryPort = port
        self.askedPort = PreviewModel.serviceport(of: url, classified: port)
        self.resolver = resolver
        self.delays = PreviewModel.delays(fast: ProcessInfo.processInfo.arguments.contains("-fast"))
        let config = WKWebViewConfiguration()
        config.websiteDataStore = store
        config.allowsInlineMediaPlayback = true
        self.webView = WKWebView(frame: .zero, configuration: config)
        super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) { fatalError() }

    private var deviceName: String? { app.row(chatId)?.deviceName }

    // MARK: Lifecycle

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = Palette.background
        buildChrome()
        buildWebView()
        buildOverlay()
        observeWebView()
        updateButtons()
        updateAddress()
        render()
        blockLoopbackAddresses { [weak self] in
            guard let self else { return }
            self.navigate(to: self.logicalURL)
        }
    }

    /// Compile the rule list that keeps IP-literal loopback addresses out of
    /// the page (`matchDomains` only knows names), then go on. A list that
    /// cannot compile is a bug, not a reason to show nothing: the proxy and
    /// the navigation policy still hold, only IP-literal subresources are
    /// unguarded.
    private func blockLoopbackAddresses(then proceed: @escaping () -> Void) {
        WKContentRuleListStore.default().compileContentRuleList(forIdentifier: "zeron-preview-loopback", encodedContentRuleList: PreviewModel.loopbackBlockRules) { [weak self] list, error in
            DispatchQueue.main.async {
                if let list { self?.webView.configuration.userContentController.add(list) }
                if let error { NSLog("preview: loopback rule list: \(error)") }
                proceed()
            }
        }
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        navigationController?.setToolbarHidden(false, animated: false)
        startWatching()
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        if isBeingDismissed || navigationController?.isBeingDismissed == true { stopWatching() }
    }

    deinit {
        timer?.invalidate()
        pathMonitor?.cancel()
        if let activeObserver { NotificationCenter.default.removeObserver(activeObserver) }
    }

    // MARK: Chrome

    private func buildChrome() {
        navigationItem.largeTitleDisplayMode = .never
        let done = UIBarButtonItem(systemItem: .close, primaryAction: UIAction { [weak self] _ in
            self?.dismiss(animated: true)
        })
        done.accessibilityIdentifier = "preview-done"
        navigationItem.leftBarButtonItem = done

        address.delegate = self
        address.accessibilityIdentifier = "preview-address"
        navigationItem.titleView = address

        backItem = UIBarButtonItem(image: UIImage(systemName: "chevron.backward"), primaryAction: UIAction { [weak self] _ in
            self?.webView.goBack()
        })
        backItem.accessibilityLabel = "Back"
        backItem.accessibilityIdentifier = "preview-back"
        forwardItem = UIBarButtonItem(image: UIImage(systemName: "chevron.forward"), primaryAction: UIAction { [weak self] _ in
            self?.webView.goForward()
        })
        forwardItem.accessibilityLabel = "Forward"
        forwardItem.accessibilityIdentifier = "preview-forward"
        reloadItem = UIBarButtonItem(image: UIImage(systemName: "arrow.clockwise"), primaryAction: UIAction { [weak self] _ in
            self?.reloadOrStop()
        })
        reloadItem.accessibilityIdentifier = "preview-reload"
        let more = UIBarButtonItem(image: UIImage(systemName: "ellipsis"), menu: UIMenu(children: [
            UIAction(title: "Copy Link", image: UIImage(systemName: "doc.on.doc")) { [weak self] _ in
                guard let self else { return }
                UIPasteboard.general.string = self.shareableURL()
                Toast.show("Link copied", in: self.view.window)
            },
            UIAction(title: "Reconnect", image: UIImage(systemName: "arrow.triangle.2.circlepath")) { [weak self] _ in
                self?.retry()
            },
        ]))
        more.accessibilityLabel = "More"
        more.accessibilityIdentifier = "preview-more"
        let flex = { UIBarButtonItem(systemItem: .flexibleSpace) }
        toolbarItems = [backItem, flex(), forwardItem, flex(), reloadItem, flex(), more]

        progress.translatesAutoresizingMaskIntoConstraints = false
        progress.progressTintColor = Palette.accent
        progress.trackTintColor = .clear
        progress.isHidden = true
    }

    private func buildWebView() {
        webView.translatesAutoresizingMaskIntoConstraints = false
        webView.navigationDelegate = self
        webView.uiDelegate = self
        webView.allowsBackForwardNavigationGestures = true
        webView.isOpaque = false
        webView.backgroundColor = Palette.background
        webView.accessibilityIdentifier = "preview-web"
        #if DEBUG
        webView.isInspectable = true
        #endif
        view.addSubview(webView)
        view.addSubview(progress)
        NSLayoutConstraint.activate([
            webView.topAnchor.constraint(equalTo: view.topAnchor),
            webView.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            webView.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            webView.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            progress.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
            progress.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            progress.trailingAnchor.constraint(equalTo: view.trailingAnchor),
        ])
    }

    private func buildOverlay() {
        overlay.translatesAutoresizingMaskIntoConstraints = false
        overlay.backgroundColor = Palette.background
        view.addSubview(overlay)

        icon.preferredSymbolConfiguration = UIImage.SymbolConfiguration(pointSize: 40, weight: .light)
        icon.tintColor = Palette.tertiary
        icon.contentMode = .scaleAspectFit
        titleLabel.font = .preferredFont(forTextStyle: .headline)
        titleLabel.textColor = Palette.text
        titleLabel.textAlignment = .center
        titleLabel.numberOfLines = 0
        titleLabel.accessibilityIdentifier = "preview-error-title"
        detailLabel.font = .preferredFont(forTextStyle: .subheadline)
        detailLabel.textColor = Palette.secondary
        detailLabel.textAlignment = .center
        detailLabel.numberOfLines = 0
        detailLabel.accessibilityIdentifier = "preview-error-detail"
        var config = UIButton.Configuration.glass()
        config.title = "Try Again"
        config.baseForegroundColor = Palette.text
        config.cornerStyle = .capsule
        retryButton.configuration = config
        retryButton.accessibilityIdentifier = "preview-retry"
        retryButton.addAction(UIAction { [weak self] _ in self?.retry() }, for: .touchUpInside)
        spinner.color = Palette.secondary

        let stack = UIStackView(arrangedSubviews: [spinner, icon, titleLabel, detailLabel, retryButton])
        stack.axis = .vertical
        stack.alignment = .center
        stack.spacing = 12
        stack.setCustomSpacing(20, after: detailLabel)
        stack.translatesAutoresizingMaskIntoConstraints = false
        overlay.addSubview(stack)
        NSLayoutConstraint.activate([
            overlay.topAnchor.constraint(equalTo: view.topAnchor),
            overlay.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            overlay.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            overlay.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            stack.centerXAnchor.constraint(equalTo: overlay.centerXAnchor),
            stack.centerYAnchor.constraint(equalTo: overlay.safeAreaLayoutGuide.centerYAnchor, constant: -30),
            stack.leadingAnchor.constraint(greaterThanOrEqualTo: overlay.layoutMarginsGuide.leadingAnchor, constant: 16),
            stack.trailingAnchor.constraint(lessThanOrEqualTo: overlay.layoutMarginsGuide.trailingAnchor, constant: -16),
            stack.widthAnchor.constraint(lessThanOrEqualToConstant: 420),
        ])
    }

    private func observeWebView() {
        observers = [
            webView.observe(\.canGoBack, options: [.new]) { [weak self] _, _ in self?.updateButtons() },
            webView.observe(\.canGoForward, options: [.new]) { [weak self] _, _ in self?.updateButtons() },
            webView.observe(\.estimatedProgress, options: [.new]) { [weak self] web, _ in
                self?.progress.setProgress(Float(web.estimatedProgress), animated: true)
            },
            webView.observe(\.isLoading, options: [.new]) { [weak self] web, _ in
                guard let self else { return }
                self.progress.isHidden = !web.isLoading
                self.updateButtons()
            },
            webView.observe(\.url, options: [.new]) { [weak self] _, _ in self?.updateAddress() },
        ]
    }

    private func updateButtons() {
        backItem.isEnabled = webView.canGoBack
        forwardItem.isEnabled = webView.canGoForward
        reloadItem.image = UIImage(systemName: webView.isLoading ? "xmark" : "arrow.clockwise")
        reloadItem.accessibilityLabel = webView.isLoading ? "Stop" : "Reload"
    }

    private func updateAddress() {
        guard !address.isFirstResponder else { return }
        address.text = shown()
    }

    /// The page on screen as the address bar writes it (before the first
    /// page, the link that was asked for).
    private func shown() -> String {
        PreviewModel.display(webView.url ?? URL(string: logicalURL), ports: ports, proxyPort: configuredPort)
    }

    /// `http://localhost:<port>/…` for the page on screen — what the link said,
    /// not the proxy port that the real URL carries.
    private func shareableURL() -> String {
        PreviewModel.shareable(webView.url ?? URL(string: logicalURL), ports: ports) ?? logicalURL
    }

    // MARK: State → overlay

    private func render() {
        guard isViewLoaded else { return }
        let showOverlay: Bool
        switch state {
        case .connecting:
            showOverlay = true
            show(spinner: true, symbol: nil, title: "Connecting to \(deviceName ?? "your computer")…", detail: nil, retry: false)
        case .loading:
            showOverlay = !hasCommitted
            show(spinner: true, symbol: nil, title: "Opening page…", detail: nil, retry: false)
        case .loaded:
            showOverlay = false
        case .failed(let failure, _):
            showOverlay = true
            let message = PreviewModel.message(failure, device: deviceName, port: failure == .noService ? (askedPort ?? primaryPort) : nil)
            show(spinner: false, symbol: message.symbol, title: message.title, detail: message.detail, retry: true)
        }
        overlay.isHidden = !showOverlay
        overlay.accessibilityIdentifier = {
            if case .failed = state { return "preview-error" }
            return showOverlay ? "preview-connecting" : nil
        }()
    }

    private func show(spinner on: Bool, symbol: String?, title: String, detail: String?, retry: Bool) {
        if on { spinner.startAnimating() } else { spinner.stopAnimating() }
        spinner.isHidden = !on
        icon.image = symbol.flatMap { UIImage(systemName: $0) }
        icon.isHidden = symbol == nil
        titleLabel.text = title
        detailLabel.text = detail
        detailLabel.isHidden = detail == nil
        retryButton.isHidden = !retry
    }

    // MARK: Asking the core

    /// A new destination: the user's, or a link in the page. Starts a fresh
    /// round of asking (the previous round's pending retries are dropped).
    private func navigate(to url: String) {
        logicalURL = url
        // A `localhost:<port>` is a service's port; a preview host (a page's
        // own link, at the proxy's port) says nothing about it.
        if case .localhost(let port, _) = classifyLink(target: url) {
            askedPort = PreviewModel.serviceport(of: url, classified: port)
        } else {
            askedPort = nil
        }
        attempt = 0
        generation += 1
        if !hasCommitted { state = .connecting; updateAddress() }
        ask(afterLoadError: nil)
    }

    /// Ask the core where `logicalURL` lives now. `afterLoadError`: the
    /// direct-failure counter when the load began, set when this is the first
    /// ask after a load that failed to connect (see
    /// `PreviewModel.afterLoadError`); the retries it schedules ask without it.
    private func ask(afterLoadError baseline: UInt64?) {
        let gen = generation
        let result = resolver.target(chatId, logicalURL)
        var step = PreviewModel.step(result, attempt: attempt, delays: delays)
        var loadFailed = false
        if let baseline, case .load(let target) = step {
            let decided = PreviewModel.afterLoadError(
                step, attempt: attempt, proxyPortUnchanged: target.proxyPort == configuredPort,
                failuresBefore: baseline, failuresNow: resolver.networkFailures()
            )
            loadFailed = decided != step
            step = decided
        }
        switch step {
        case .load(let target):
            attempt = 0
            load(target)
        case .retry(let after):
            attempt += 1
            state = .connecting
            DispatchQueue.main.asyncAfter(deadline: .now() + after) { [weak self] in
                guard let self, self.generation == gen else { return }
                // Not the first ask after the failed load any more: a
                // recovery, whatever the port.
                self.ask(afterLoadError: nil)
            }
        case .fail(let failure):
            state = .failed(failure, fromAsk: !loadFailed)
        }
    }

    /// Route the webview's store through the proxy for these hosts, then load.
    private func load(_ target: PreviewTarget) {
        let host = target.hostname.lowercased()
        if ports[host] == nil, let askedPort { ports[host] = askedPort }
        if configuredPort != target.proxyPort || !hostnames.contains(host) {
            if !hostnames.contains(host) { hostnames.append(host) }
            configureProxy(port: target.proxyPort)
        }
        guard let url = URL(string: target.url) else {
            state = .failed(.notLocalhost, fromAsk: false)
            return
        }
        failuresAtLoad = resolver.networkFailures()
        state = .loading
        webView.load(URLRequest(url: url))
    }

    private func configureProxy(port: UInt16) {
        configuredPort = port
        guard let port = NWEndpoint.Port(rawValue: port) else { return }
        var proxy = ProxyConfiguration(httpCONNECTProxy: .hostPort(host: "127.0.0.1", port: port), tlsOptions: nil)
        // The preview hosts ride the proxy, and so do the loopback names
        // (the proxy refuses all but the catalog's preview hosts): nothing a
        // page fetches reaches this phone's own loopback. No failover to a
        // direct connection if the proxy is down.
        proxy.matchDomains = hostnames + PreviewModel.loopbackNames
        proxy.allowFailover = false
        store.proxyConfigurations = [proxy]
    }

    /// The page failed to connect: the proxy may have moved, the device may
    /// have dropped, or the network is the cause. Give the core's counter a
    /// moment to include this failure, then ask again.
    private func handleLoadError(_ error: Error, failingURL: URL?) {
        guard PreviewModel.isConnectionError(error) else { return }
        let baseline = failuresAtLoad
        if let failing = failingURL?.absoluteString { logicalURL = failing }
        attempt = 0
        generation += 1
        let gen = generation
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) { [weak self] in
            guard let self, self.generation == gen else { return }
            self.ask(afterLoadError: baseline)
        }
    }

    /// Try again from the start (button, menu, foreground, network change):
    /// the proxy is asked about again, and if it is where it was the page
    /// is simply loaded again.
    private func retry() {
        attempt = 0
        generation += 1
        ask(afterLoadError: nil)
    }

    private func reloadOrStop() {
        if webView.isLoading {
            webView.stopLoading()
        } else if webView.url != nil, state == .loaded {
            webView.reload()
        } else {
            retry()
        }
    }

    // MARK: Watching for a moved proxy

    private func startWatching() {
        guard timer == nil else { return }
        timer = Timer.scheduledTimer(withTimeInterval: 2, repeats: true) { [weak self] _ in self?.tick() }
        activeObserver = NotificationCenter.default.addObserver(forName: UIApplication.didBecomeActiveNotification, object: nil, queue: .main) { [weak self] _ in
            // The app's own foreground handling (the core re-checks its proxy)
            // ran first; ask now, the timer asks again.
            self?.refresh()
        }
        let monitor = NWPathMonitor()
        monitor.pathUpdateHandler = { [weak self] _ in
            DispatchQueue.main.async {
                guard let self else { return }
                // The first report is the current path, not a change.
                if self.sawFirstPath { self.refresh() }
                self.sawFirstPath = true
            }
        }
        monitor.start(queue: .global(qos: .utility))
        pathMonitor = monitor
    }

    private func stopWatching() {
        timer?.invalidate()
        timer = nil
        pathMonitor?.cancel()
        pathMonitor = nil
        if let activeObserver { NotificationCenter.default.removeObserver(activeObserver) }
        activeObserver = nil
    }

    /// The screen came back or the network changed: anything that isn't a
    /// healthy page asks again from the start; a healthy one checks the port.
    private func refresh() {
        if case .failed = state { retry() } else { tick() }
    }

    /// Cheap (an atomic read in the core): did the proxy move, or did the
    /// core's answer for a failed ask change?
    private func tick() {
        switch state {
        case .failed(_, fromAsk: true):
            // Offline / no service / no direct path can clear on their own:
            // the device returns, the dev server starts, the proxy rebinds.
            if case .success(let target) = resolver.target(chatId, logicalURL) {
                attempt = 0
                generation += 1
                load(target)
            }
        case .loading, .loaded:
            if case .success(let target) = resolver.target(chatId, logicalURL), target.proxyPort != configuredPort {
                // The listener moved: the page's origin (and every request
                // through the old port) is dead; open the same page again.
                load(target)
            }
        case .connecting, .failed:
            break
        }
    }

    // MARK: Leaving the preview host

    /// A navigation the page asked for that isn't the preview host at the
    /// proxy's port: another localhost address goes back through the core
    /// (the phone's own loopback is never loaded), a web page opens in the
    /// in-app browser — only for a tap, a script's redirect opens nothing —
    /// anything else is dead.
    private func leave(to url: URL, tapped: Bool) {
        switch classifyLink(target: url.absoluteString) {
        case .localhost:
            navigate(to: url.absoluteString)
        case .web:
            let scheme = url.scheme?.lowercased()
            guard tapped, scheme == "http" || scheme == "https" else { return }
            let safari = SFSafariViewController(url: url)
            safari.preferredControlTintColor = Palette.accent
            present(safari, animated: true)
        default:
            break
        }
    }

    private func isPreviewURL(_ url: URL) -> Bool {
        // A trailing dot names the same host.
        guard url.scheme?.lowercased() == "http", var host = url.host?.lowercased(), let configuredPort else { return false }
        if host.hasSuffix(".") { host.removeLast() }
        guard hostnames.contains(host) else { return false }
        return (url.port ?? 80) == Int(configuredPort)
    }
}

// MARK: - Address bar

extension PreviewViewController: UITextFieldDelegate {
    func textFieldDidBeginEditing(_ textField: UITextField) {
        // Edit what the link said, not the proxy's authority.
        textField.text = shown()
        DispatchQueue.main.async { textField.selectAll(nil) }
    }

    func textFieldDidEndEditing(_ textField: UITextField) {
        updateAddress()
    }

    func textFieldShouldReturn(_ textField: UITextField) -> Bool {
        let typed = PreviewModel.normalized(textField.text ?? "")
        textField.resignFirstResponder()
        guard case .localhost = classifyLink(target: typed) else {
            Toast.show(PreviewModel.message(.notLocalhost, device: deviceName, port: nil).title, in: view.window)
            return true
        }
        navigate(to: typed)
        return true
    }
}

// MARK: - Webview

extension PreviewViewController: WKNavigationDelegate, WKUIDelegate {
    func webView(_ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction, decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        // Frames inside the page are the page's business (they don't leave
        // the proxy's reach unless the page sends them elsewhere).
        guard navigationAction.targetFrame?.isMainFrame != false else { return decisionHandler(.allow) }
        guard let url = navigationAction.request.url else { return decisionHandler(.cancel) }
        if url.scheme?.lowercased() == "about" { return decisionHandler(.allow) }
        if isPreviewURL(url) { return decisionHandler(.allow) }
        decisionHandler(.cancel)
        leave(to: url, tapped: navigationAction.navigationType == .linkActivated)
    }

    func webView(_ webView: WKWebView, didStartProvisionalNavigation navigation: WKNavigation!) {
        failuresAtLoad = resolver.networkFailures()
        if case .failed = state { return }
        if state != .loading { state = .loading }
    }

    func webView(_ webView: WKWebView, didCommit navigation: WKNavigation!) {
        hasCommitted = true
        if let url = webView.url { logicalURL = url.absoluteString }
        state = .loaded
        updateAddress()
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        if case .loading = state { state = .loaded }
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        handleLoadError(error, failingURL: (error as NSError).userInfo[NSURLErrorFailingURLErrorKey] as? URL)
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        handleLoadError(error, failingURL: (error as NSError).userInfo[NSURLErrorFailingURLErrorKey] as? URL)
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        webView.reload()
    }

    /// `target=_blank` / `window.open`: the same screen, through the same checks.
    func webView(_ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration, for navigationAction: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? {
        if let url = navigationAction.request.url {
            if isPreviewURL(url) { webView.load(URLRequest(url: url)) } else { leave(to: url, tapped: navigationAction.navigationType == .linkActivated) }
        }
        return nil
    }

    func webView(_ webView: WKWebView, runJavaScriptAlertPanelWithMessage message: String, initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping () -> Void) {
        // Something else is on screen (the in-app browser, another alert):
        // present nothing, but the page must still be answered.
        guard presentedViewController == nil else { return completionHandler() }
        let alert = UIAlertController(title: nil, message: message, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "OK", style: .default) { _ in completionHandler() })
        present(alert, animated: true)
    }

    func webView(_ webView: WKWebView, runJavaScriptConfirmPanelWithMessage message: String, initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping (Bool) -> Void) {
        guard presentedViewController == nil else { return completionHandler(false) }
        let alert = UIAlertController(title: nil, message: message, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel) { _ in completionHandler(false) })
        alert.addAction(UIAlertAction(title: "OK", style: .default) { _ in completionHandler(true) })
        present(alert, animated: true)
    }
}

/// The address field: a pill that takes the bar's whole width.
private final class AddressField: UITextField {
    override init(frame: CGRect) {
        super.init(frame: frame)
        font = .systemFont(ofSize: 15)
        textColor = Palette.text
        backgroundColor = Palette.controlFill
        layer.cornerRadius = 18
        layer.cornerCurve = .continuous
        textAlignment = .center
        keyboardType = .URL
        returnKeyType = .go
        autocapitalizationType = .none
        autocorrectionType = .no
        spellCheckingType = .no
        clearButtonMode = .whileEditing
        adjustsFontSizeToFitWidth = false
        placeholder = "localhost"
    }

    required init?(coder: NSCoder) { fatalError() }

    override var intrinsicContentSize: CGSize { CGSize(width: 10_000, height: 36) }

    override func textRect(forBounds bounds: CGRect) -> CGRect { bounds.insetBy(dx: 14, dy: 0) }
    override func editingRect(forBounds bounds: CGRect) -> CGRect { bounds.insetBy(dx: 14, dy: 0) }
    override func placeholderRect(forBounds bounds: CGRect) -> CGRect { bounds.insetBy(dx: 14, dy: 0) }
}

// MARK: - Opening it

extension UIViewController {
    /// A localhost link in the transcript of `chatId`'s chat: the page on the
    /// computer running the chat, in the preview screen. Only ever the chat's
    /// computer's localhost, never the phone's.
    func presentLocalhostPreview(chatId: String, url: String, port: UInt16, app: AppModel) {
        guard let resolver = app.previewResolver else {
            return Toast.show("Couldn't open the preview. Try again.", in: view.window)
        }
        let preview = PreviewViewController(app: app, chatId: chatId, url: url, port: port, resolver: resolver)
        let nav = UINavigationController(rootViewController: preview)
        nav.modalPresentationStyle = .fullScreen
        nav.isToolbarHidden = false
        (presentedViewController ?? self).present(nav, animated: true)
    }
}

import UIKit

protocol AppRouter: AnyObject {
    func openSession(_ chatId: String)
    func presentNewSession(prompt: String?, plain: Bool)
    func showSettings()
    func showSearch()
}

extension AppRouter {
    func presentNewSession(prompt: String?) { presentNewSession(prompt: prompt, plain: false) }
}

enum NewSessionMenu {
    static func make(_ router: @escaping () -> AppRouter?) -> UIMenu {
        UIMenu(children: [
            UIAction(title: "New Chat", subtitle: "No project", image: UIImage(systemName: "bubble.left")) { _ in
                router()?.presentNewSession(prompt: nil, plain: true)
            },
            UIAction(title: "New Session", image: UIImage(systemName: "square.and.pencil")) { _ in
                router()?.presentNewSession(prompt: nil, plain: false)
            },
        ])
    }
}

final class SplitRootController: UISplitViewController, UISplitViewControllerDelegate, UINavigationControllerDelegate, AppRouter {
    private let app: AppModel
    private let sidebar: SidebarViewController
    private let detail = UINavigationController()
    private let inspector = UINavigationController()
    private var inspectorChatId: String?
    private var modeBeforeInspector: UISplitViewController.DisplayMode?
    private lazy var tabs = MainTabController(app: app)
    private(set) var currentChatId: String?

    init(app: AppModel) {
        self.app = app
        self.sidebar = SidebarViewController(app: app)
        super.init(style: .doubleColumn)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = Palette.background
        delegate = self
        preferredDisplayMode = .oneBesideSecondary
        preferredSplitBehavior = .tile
        preferredPrimaryColumnWidth = 360
        minimumPrimaryColumnWidth = 320
        maximumPrimaryColumnWidth = 400
        primaryBackgroundStyle = .none
        displayModeButtonVisibility = .never
        setViewController(sidebar, for: .primary)
        detail.navigationBar.titleTextAttributes = [.font: Fonts.ui(.sansSemibold, 17), .foregroundColor: Palette.text]
        detail.navigationBar.tintColor = Palette.text
        detail.delegate = self
        setViewController(detail, for: .secondary)
        inspector.navigationBar.titleTextAttributes = [.font: Fonts.ui(.sansSemibold, 17), .foregroundColor: Palette.text]
        inspector.navigationBar.tintColor = Palette.text
        inspector.view.backgroundColor = Palette.background
        preferredInspectorColumnWidth = 400
        minimumInspectorColumnWidth = 340
        maximumInspectorColumnWidth = 480
        setViewController(inspector, for: .inspector)
        hide(.inspector)
        setViewController(tabs, for: .compact)
        registerForTraitChanges([UITraitVerticalSizeClass.self]) { (self: SplitRootController, _) in
            self.syncCollapse()
        }
        syncCollapse()
    }

    private func syncCollapse() {
        if traitCollection.verticalSizeClass == .compact {
            traitOverrides.horizontalSizeClass = .compact
        } else if traitOverrides.contains(UITraitHorizontalSizeClass.self) {
            traitOverrides.remove(UITraitHorizontalSizeClass.self)
        }
    }

    override func viewIsAppearing(_ animated: Bool) {
        super.viewIsAppearing(animated)
        if !isCollapsed, detail.viewControllers.isEmpty { showDraft(prompt: nil, focus: false) }
    }

    override func viewWillLayoutSubviews() {
        super.viewWillLayoutSubviews()
        let minimum: CGFloat = view.bounds.width < 700 ? 280 : 320
        if minimumPrimaryColumnWidth != minimum { minimumPrimaryColumnWidth = minimum }
    }

    override var keyCommands: [UIKeyCommand]? {
        [
            UIKeyCommand(title: "New Session", action: #selector(newSessionCommand), input: "n", modifierFlags: .command),
            UIKeyCommand(title: "New Chat", action: #selector(newChatCommand), input: "n", modifierFlags: [.command, .shift]),
            UIKeyCommand(title: "Search", action: #selector(searchCommand), input: "f", modifierFlags: [.command, .shift]),
            UIKeyCommand(title: "Toggle Sidebar", action: #selector(toggleSidebarCommand), input: "b", modifierFlags: .command),
        ]
    }

    @objc private func newSessionCommand() { presentNewSession(prompt: nil) }
    @objc private func newChatCommand() { presentNewSession(prompt: nil, plain: true) }
    @objc private func searchCommand() { showSearch() }
    @objc private func toggleSidebarCommand() {
        setSidebarShown(displayMode == .secondaryOnly)
    }

    func setSidebarShown(_ shown: Bool) {
        modeBeforeInspector = nil
        UIView.animate(withDuration: 0.3) {
            self.preferredDisplayMode = shown ? .oneBesideSecondary : .secondaryOnly
        }
    }

    private func syncDetailChrome(mode: UISplitViewController.DisplayMode? = nil, animated: Bool = false) {
        guard let root = detail.viewControllers.first else { return }
        let hidden = !isCollapsed && (mode ?? displayMode) == .secondaryOnly
        var items: [UIBarButtonItem] = []
        if hidden {
            let show = UIBarButtonItem(image: UIImage(systemName: "sidebar.left"), primaryAction: UIAction { [weak self] _ in
                self?.setSidebarShown(true)
            })
            show.accessibilityLabel = "Show Sidebar"
            show.accessibilityIdentifier = "sidebar-show"
            show.menuRepresentation = UIAction(title: "Show Sidebar", image: UIImage(systemName: "sidebar.left")) { [weak self] _ in
                self?.setSidebarShown(true)
            }
            items.append(show)
            if !(root is NewSessionViewController) {
                let compose = UIBarButtonItem(image: UIImage(systemName: "square.and.pencil"), primaryAction: UIAction { [weak self] _ in
                    self?.presentNewSession(prompt: nil)
                })
                compose.accessibilityLabel = "New session"
                compose.accessibilityIdentifier = "detail-new-session"
                compose.menu = NewSessionMenu.make { [weak self] in self }
                compose.menuRepresentation = UIAction(title: "New Session", image: UIImage(systemName: "square.and.pencil")) { [weak self] _ in
                    self?.presentNewSession(prompt: nil)
                }
                items.append(compose)
            }
        }
        let current = root.navigationItem.leftBarButtonItems ?? []
        guard current.map(\.accessibilityIdentifier) != items.map(\.accessibilityIdentifier) else { return }
        root.navigationItem.leftItemsSupplementBackButton = true
        root.navigationItem.setLeftBarButtonItems(items.isEmpty ? nil : items, animated: animated)
    }

    func splitViewController(_ svc: UISplitViewController, willChangeTo displayMode: UISplitViewController.DisplayMode) {
        syncDetailChrome(mode: displayMode, animated: view.window != nil)
    }

    func splitViewControllerDidExpand(_ svc: UISplitViewController) {
        syncDetailChrome()
    }

    func navigationController(_ nav: UINavigationController, willShow vc: UIViewController, animated: Bool) {
        if nav === detail { syncDetailChrome() }
    }

    func openSession(_ chatId: String) {
        if presentedViewController != nil { dismiss(animated: true) }
        guard !isCollapsed else { return tabs.openSession(chatId) }
        if currentChatId == chatId, detail.viewControllers.first is SessionViewController { return }
        followInspector(to: chatId)
        guard let session = SessionViewController(app: app, chatId: chatId) else {
            return showSessionOpenError()
        }
        currentChatId = chatId
        sidebar.currentChatId = chatId
        detail.setViewControllers([session], animated: false)
    }

    private func showSessionOpenError() {
        if presentedViewController != nil { dismiss(animated: false) }
        view.endEditing(true)
        showDraft(prompt: nil, focus: false)
        sidebar.showSessions()
        show(.primary)
        Toast.show("Couldn't open session. Try again.", in: view.window)
    }

    func presentNewSession(prompt: String?, plain: Bool) {
        guard !isCollapsed else { return tabs.presentNewSession(prompt: prompt, plain: plain) }
        Feel.mark("new.tap")
        showDraft(prompt: prompt, focus: true, plain: plain)
    }

    func showDraft(prompt: String?, focus: Bool, plain: Bool = false) {
        currentChatId = nil
        sidebar.currentChatId = nil
        let draft = NewSessionViewController(app: app, prompt: prompt, embedded: true, plain: plain) { [weak self] chatId, handoff in
            guard let self, let handoff, let window = self.view.window, !self.isCollapsed else {
                self?.openSession(chatId)
                return
            }
            guard let session = SessionViewController(app: self.app, chatId: chatId) else {
                return self.showSessionOpenError()
            }
            self.currentChatId = chatId
            self.sidebar.currentChatId = chatId
            UIView.performWithoutAnimation {
                self.detail.setViewControllers([session], animated: false)
                self.view.layoutIfNeeded()
                session.prepareArrival()
            }
            DraftHandoffAnimator.run(handoff, into: session, window: window)
        }
        draft.focusOnAppear = focus
        detail.setViewControllers([draft], animated: false)
    }

    func showSettings() {
        guard !isCollapsed else { return tabs.showSettings() }
        let nav = MainTabController.nav(MoreViewController(app: app))
        nav.modalPresentationStyle = .formSheet
        nav.topViewController?.navigationItem.rightBarButtonItem = UIBarButtonItem(systemItem: .done, primaryAction: UIAction { [weak nav] _ in
            nav?.dismiss(animated: true)
        })
        present(nav, animated: true)
    }

    func showSearch() {
        guard !isCollapsed else { return tabs.showSearch() }
        if displayMode == .secondaryOnly { show(.primary) }
        sidebar.focusSearch()
    }

    func sessionDidAppear(_ chatId: String) {
        currentChatId = chatId
        sidebar.currentChatId = chatId
        followInspector(to: chatId)
    }

    private var inspectorShown: Bool { isShowing(.inspector) }

    func toggleCompanions(for chatId: String, section: CompanionsViewController.Section?) {
        if inspectorShown, inspectorChatId == chatId, inspector.viewControllers.count == 1 {
            return hideCompanions()
        }
        let root = companionsRoot(for: chatId)
        root.initialSection = section
        inspector.setViewControllers([root], animated: false)
        revealInspector()
    }

    func sidebarToolbarMidY(in window: UIWindow) -> CGFloat? {
        guard !isCollapsed, displayMode != .secondaryOnly else { return nil }
        return sidebar.toolbarMidY(in: window)
    }

    func showCompanion(_ vc: UIViewController, for chatId: String) {
        let root = companionsRoot(for: chatId)
        if inspectorShown, inspector.viewControllers.first === root {
            inspector.setViewControllers([root, vc], animated: true)
        } else {
            inspector.setViewControllers([root, vc], animated: false)
            revealInspector()
        }
    }

    func closeCompanion(_ vc: UIViewController) {
        if inspector.viewControllers.count > 1, inspector.viewControllers.last === vc {
            inspector.popViewController(animated: true)
        } else {
            hideCompanions()
        }
    }

    func hideCompanions() {
        view.endEditing(true)
        hide(.inspector)
        if let mode = modeBeforeInspector {
            modeBeforeInspector = nil
            UIView.animate(withDuration: 0.3) { self.preferredDisplayMode = mode }
        }
    }

    private func companionsRoot(for chatId: String) -> CompanionsViewController {
        if inspectorChatId == chatId, let root = inspector.viewControllers.first as? CompanionsViewController { return root }
        inspectorChatId = chatId
        let root = CompanionsViewController(app: app, chatId: chatId, inSheet: false)
        root.close = { [weak self] in self?.hideCompanions() }
        root.showsClose = isCollapsed
        root.open = { [weak self] vc in self?.inspector.pushViewController(vc, animated: true) }
        root.openSideChat = { [weak self] id in
            guard let self, let vc = SessionViewController(app: self.app, chatId: id) else { return }
            vc.isCompanion = true
            self.inspector.pushViewController(vc, animated: true)
        }
        return root
    }

    private func revealInspector() {
        if view.bounds.width < 1100, displayMode != .secondaryOnly, modeBeforeInspector == nil {
            modeBeforeInspector = preferredDisplayMode
            UIView.animate(withDuration: 0.3) { self.preferredDisplayMode = .secondaryOnly }
        }
        show(.inspector)
    }

    private func followInspector(to chatId: String) {
        guard inspectorShown, inspectorChatId != chatId else { return }
        inspector.setViewControllers([companionsRoot(for: chatId)], animated: false)
    }

    func sessionDidClose(_ chatId: String) {
        guard isCollapsed, currentChatId == chatId else { return }
        currentChatId = nil
        sidebar.currentChatId = nil
    }

    func splitViewController(_ svc: UISplitViewController, topColumnForCollapsingToProposedTopColumn proposed: UISplitViewController.Column) -> UISplitViewController.Column {
        if let mode = modeBeforeInspector { preferredDisplayMode = mode }
        modeBeforeInspector = nil
        (inspector.viewControllers.first as? CompanionsViewController)?.showsClose = true
        if let session = detail.viewControllers.first as? SessionViewController {
            session.navigationItem.leftBarButtonItems = nil
            session.relocating = true
            detail.setViewControllers([], animated: false)
            tabs.adoptSession(session)
            session.relocating = false
            return .compact
        }
        let chatId = currentChatId
        DispatchQueue.main.async {
            if self.detail.viewControllers.first is SessionViewController {
                self.detail.setViewControllers([], animated: false)
            }
            if let chatId { self.tabs.openSession(chatId) }
        }
        return .compact
    }

    func splitViewController(_ svc: UISplitViewController, displayModeForExpandingToProposedDisplayMode proposed: UISplitViewController.DisplayMode) -> UISplitViewController.DisplayMode {
        (inspector.viewControllers.first as? CompanionsViewController)?.showsClose = false
        if let session = tabs.releaseSession() {
            currentChatId = session.chatId
            sidebar.currentChatId = session.chatId
            detail.setViewControllers([session], animated: false)
            session.relocating = false
            return proposed
        }
        DispatchQueue.main.async {
            let current = self.currentChatId
            self.tabs.popToFrontPage()
            let shown = (self.detail.viewControllers.first as? SessionViewController)?.chatId
            if let chatId = current {
                if shown != chatId {
                    guard let session = SessionViewController(app: self.app, chatId: chatId) else {
                        return self.showSessionOpenError()
                    }
                    self.detail.setViewControllers([session], animated: false)
                }
                self.sidebar.currentChatId = chatId
            } else if self.detail.viewControllers.isEmpty {
                self.showDraft(prompt: nil, focus: false)
            }
        }
        return proposed
    }
}

final class SidebarViewController: UIViewController, UISearchResultsUpdating {
    private let app: AppModel
    private let list: SessionsViewController
    private let nav: UINavigationController
    private let search = UISearchController(searchResultsController: nil)
    private var voiceBar: VoiceBarItem?
    private let toolbarProbe = UIView(frame: .zero)
    private var voiceToken: AnyObject?
    private var workspaceToken: AnyObject?

    var currentChatId: String? {
        get { list.currentChatId }
        set { list.currentChatId = newValue }
    }

    func toolbarMidY(in window: UIWindow) -> CGFloat? {
        guard !nav.isToolbarHidden, toolbarProbe.window === window else { return nil }
        return toolbarProbe.convert(CGPoint.zero, to: window).y
    }

    init(app: AppModel) {
        self.app = app
        self.list = SessionsViewController(app: app)
        self.nav = MainTabController.nav(list)
        super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = Palette.background
        addChild(nav)
        nav.view.frame = view.bounds
        nav.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(nav.view)
        nav.didMove(toParent: self)

        _ = list.view
        search.searchResultsUpdater = self
        search.obscuresBackgroundDuringPresentation = false
        search.hidesNavigationBarDuringPresentation = false
        search.searchBar.placeholder = "Search"
        search.searchBar.searchTextField.accessibilityIdentifier = "sidebar-search"
        list.navigationItem.searchController = search
        list.navigationItem.hidesSearchBarWhenScrolling = false
        list.navigationItem.preferredSearchBarPlacement = .stacked
        let settings = UIBarButtonItem(image: UIImage(systemName: "gearshape"), primaryAction: UIAction { [weak self] _ in
            self?.router?.showSettings()
        })
        settings.accessibilityLabel = "Settings"
        settings.accessibilityIdentifier = "sidebar-settings"
        let options = UIBarButtonItem(image: UIImage(systemName: "ellipsis"), menu: list.optionsMenu())
        options.accessibilityIdentifier = "sessions-options"
        options.accessibilityLabel = "Options"
        let compose = UIBarButtonItem(image: UIImage(systemName: "plus"), primaryAction: UIAction { [weak self] _ in
            self?.router?.presentNewSession(prompt: nil)
        })
        compose.style = .prominent
        compose.tintColor = Palette.accent
        compose.accessibilityLabel = "New session"
        compose.accessibilityIdentifier = "new-session"
        compose.menu = NewSessionMenu.make { [weak self] in self?.router }
        list.navigationItem.rightBarButtonItem = nil
        let hide = UIBarButtonItem(image: UIImage(systemName: "sidebar.left"), primaryAction: UIAction { [weak self] _ in
            (self?.splitViewController as? SplitRootController)?.setSidebarShown(false)
        })
        hide.accessibilityLabel = "Hide Sidebar"
        hide.accessibilityIdentifier = "sidebar-hide"
        list.navigationItem.leftBarButtonItem = hide
        toolbarProbe.isUserInteractionEnabled = false
        let probe = UIBarButtonItem(customView: toolbarProbe)
        probe.hidesSharedBackground = true
        probe.sharesBackground = false
        probe.isAccessibilityElement = false
        list.toolbarItems = [settings, options, .flexibleSpace(), probe, compose]
        nav.isToolbarHidden = false
        let voiceBar = VoiceBarItem(app: app, host: self)
        self.voiceBar = voiceBar
        let syncVoice = { [weak self, weak voiceBar] in
            guard let self, let voiceBar else { return }
            let items = voiceBar.visible ? [settings, options, .flexibleSpace(), probe, voiceBar.item, compose] : [settings, options, .flexibleSpace(), probe, compose]
            if self.list.toolbarItems?.count != items.count {
                self.list.setToolbarItems(items, animated: self.view.window != nil)
            }
        }
        voiceToken = app.voice.observe(syncVoice)
        workspaceToken = app.observe(syncVoice)
        syncVoice()

        let edge = UIView()
        edge.backgroundColor = Palette.hairline
        edge.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(edge)
        NSLayoutConstraint.activate([
            edge.topAnchor.constraint(equalTo: view.topAnchor),
            edge.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            edge.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            edge.widthAnchor.constraint(equalToConstant: 1 / max(1, traitCollection.displayScale)),
        ])
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        navigationController?.setNavigationBarHidden(true, animated: false)
    }

    func updateSearchResults(for searchController: UISearchController) {
        list.query = searchController.searchBar.text ?? ""
    }

    func focusSearch() {
        nav.popToRootViewController(animated: false)
        search.searchBar.becomeFirstResponder()
    }

    func showSessions() {
        search.isActive = false
        search.searchBar.text = ""
        list.query = ""
        nav.popToRootViewController(animated: false)
    }
}

extension UIViewController {
    var router: AppRouter? { view.window?.rootViewController as? AppRouter }
}
